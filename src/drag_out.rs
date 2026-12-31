use crate::capture::decode_png_to_rgba;
use crate::clipboard::{build_hdrop_bytes, encode_rgba_to_dib};
use crate::model::{ClipItem, ClipKind};
use crate::transform::expand_snippet_tokens;
use crate::ui::edge_drop::set_drag_out_suppressed;
use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::path::Path;
use windows::core::{implement, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, E_NOTIMPL, HGLOBAL, OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumSTATDATA,
    DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, CF_DIB, CF_HDROP, CF_UNICODETEXT, DROPEFFECT,
    DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};

const DATADIR_GET: u32 = 1;

#[derive(Clone)]
struct FormatEntry {
    format: u16,
    bytes: Vec<u8>,
}

fn make_formatetc(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn bytes_to_hglobal_medium(bytes: &[u8]) -> windows::core::Result<STGMEDIUM> {
    unsafe {
        let hglobal: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())?;
        let ptr = GlobalLock(hglobal) as *mut u8;
        if ptr.is_null() {
            return Err(windows::core::Error::from_hresult(HRESULT(0x8007000E_u32 as i32)));
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(hglobal);
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }
}

#[implement(IEnumFORMATETC)]
struct FormatEnumerator {
    formats: Vec<u16>,
    index: Cell<usize>,
}

impl IEnumFORMATETC_Impl for FormatEnumerator_Impl {
    fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
        if rgelt.is_null() {
            return HRESULT(0x80070057_u32 as i32); // E_INVALIDARG
        }
        let mut fetched = 0u32;
        let mut idx = self.index.get();
        while fetched < celt && idx < self.formats.len() {
            unsafe {
                *rgelt.add(fetched as usize) = make_formatetc(self.formats[idx]);
            }
            fetched += 1;
            idx += 1;
        }
        self.index.set(idx);
        if !pceltfetched.is_null() {
            unsafe {
                *pceltfetched = fetched;
            }
        }
        if fetched == celt {
            S_OK
        } else {
            S_FALSE
        }
    }

    fn Skip(&self, celt: u32) -> windows::core::Result<()> {
        let next = self.index.get().saturating_add(celt as usize);
        if next <= self.formats.len() {
            self.index.set(next);
            Ok(())
        } else {
            self.index.set(self.formats.len());
            Err(windows::core::Error::from_hresult(S_FALSE))
        }
    }

    fn Reset(&self) -> windows::core::Result<()> {
        self.index.set(0);
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IEnumFORMATETC> {
        let cloned = FormatEnumerator {
            formats: self.formats.clone(),
            index: Cell::new(self.index.get()),
        };
        Ok(cloned.into())
    }
}

#[implement(IDataObject)]
struct ClipDataObject {
    entries: Vec<FormatEntry>,
}

impl ClipDataObject {
    fn find_matching(&self, fe: &FORMATETC) -> Option<&FormatEntry> {
        if fe.dwAspect != DVASPECT_CONTENT.0 {
            return None;
        }
        if (fe.tymed & (TYMED_HGLOBAL.0 as u32)) == 0 {
            return None;
        }
        self.entries.iter().find(|e| e.format == fe.cfFormat)
    }
}

impl IDataObject_Impl for ClipDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(windows::core::Error::from_hresult(DV_E_FORMATETC));
        }
        let fe = unsafe { &*pformatetcin };
        let Some(entry) = self.find_matching(fe) else {
            return Err(windows::core::Error::from_hresult(DV_E_FORMATETC));
        };
        bytes_to_hglobal_medium(&entry.bytes)
    }

    fn GetDataHere(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *mut STGMEDIUM,
    ) -> windows::core::Result<()> {
        Err(windows::core::Error::from_hresult(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return DV_E_FORMATETC;
        }
        let fe = unsafe { &*pformatetc };
        if self.find_matching(fe).is_some() {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if !pformatetcout.is_null() {
            unsafe {
                (*pformatetcout).ptd = std::ptr::null_mut();
            }
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *const STGMEDIUM,
        _frelease: BOOL,
    ) -> windows::core::Result<()> {
        Err(windows::core::Error::from_hresult(E_NOTIMPL))
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> windows::core::Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET {
            return Err(windows::core::Error::from_hresult(E_NOTIMPL));
        }
        let formats = self.entries.iter().map(|e| e.format).collect();
        let enumerator = FormatEnumerator {
            formats,
            index: Cell::new(0),
        };
        Ok(enumerator.into())
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Option<&IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(windows::core::Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> windows::core::Result<()> {
        Err(windows::core::Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(windows::core::Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }
}

#[implement(IDropSource)]
struct ClipDropSource;

impl IDropSource_Impl for ClipDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

struct SuppressGuard;

impl SuppressGuard {
    fn new() -> Self {
        set_drag_out_suppressed(true);
        Self
    }
}

impl Drop for SuppressGuard {
    fn drop(&mut self) {
        set_drag_out_suppressed(false);
    }
}

fn reg_format(name: &str) -> u16 {
    let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) as u16 }
}

fn utf16_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for ch in s.encode_utf16() {
        out.extend_from_slice(&ch.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn start_clip_drag_out(item: &ClipItem, blobs_dir: &Path) -> Result<bool, String> {
    let mut entries = Vec::new();

    match item.kind {
        ClipKind::Text => {
            let expanded = expand_snippet_tokens(item.text_content.as_deref().unwrap_or(""));
            entries.push(FormatEntry {
                format: CF_UNICODETEXT.0,
                bytes: utf16_bytes(&expanded),
            });
            if let Some(html) = item.html_content.as_deref() {
                let fmt_html = reg_format("HTML Format");
                if fmt_html != 0 && !expanded.contains("{{") {
                    let mut hb = html.as_bytes().to_vec();
                    if !hb.ends_with(&[0]) {
                        hb.push(0);
                    }
                    entries.push(FormatEntry {
                        format: fmt_html,
                        bytes: hb,
                    });
                }
            }
        }
        ClipKind::Image => {
            let rel = item
                .blob_rel_path
                .as_deref()
                .ok_or_else(|| "Missing image file".to_string())?;
            let full_path = blobs_dir.join(rel);
            if !full_path.exists() {
                return Err("Image file not found on disk".to_string());
            }
            let png_bytes = std::fs::read(&full_path).map_err(|e| format!("read image: {e}"))?;
            // 1. CF_HDROP pointing to the lossless PNG (Discord, WhatsApp, Chrome, Gmail, Figma, Explorer)
            let path_str = full_path.to_string_lossy().to_string();
            entries.push(FormatEntry {
                format: CF_HDROP.0,
                bytes: build_hdrop_bytes(&[path_str]),
            });
            // 2. Raw lossless PNG format
            let fmt_png = reg_format("PNG");
            if fmt_png != 0 {
                entries.push(FormatEntry {
                    format: fmt_png,
                    bytes: png_bytes.clone(),
                });
            }
            // 3. Universal CF_DIB fallback for Paint / Word / PowerPoint
            if let Ok((rgba, w, h)) = decode_png_to_rgba(&png_bytes) {
                entries.push(FormatEntry {
                    format: CF_DIB.0,
                    bytes: encode_rgba_to_dib(&rgba, w, h),
                });
            }
        }
        ClipKind::Files => {
            if item.files.is_empty() {
                return Err("No files in clip".to_string());
            }
            entries.push(FormatEntry {
                format: CF_HDROP.0,
                bytes: build_hdrop_bytes(&item.files),
            });
            entries.push(FormatEntry {
                format: CF_UNICODETEXT.0,
                bytes: utf16_bytes(&item.files.join("\r\n")),
            });
        }
    }

    if entries.is_empty() {
        return Ok(false);
    }

    let _guard = SuppressGuard::new();
    let data_obj: IDataObject = ClipDataObject { entries }.into();
    let drop_src: IDropSource = ClipDropSource.into();
    let mut effect = DROPEFFECT_NONE;
    let hr = unsafe { DoDragDrop(&data_obj, &drop_src, DROPEFFECT_COPY, &mut effect) };
    Ok(hr == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE)
}
