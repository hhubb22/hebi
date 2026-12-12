#![cfg(not(target_arch = "wasm32"))]

//! UI-thread ABI for the Windows host probe. Pointers remain valid until
//! release on the same thread. View lifetime and buffer lifetime are separate.
use hebi::raster::{Affine, Format, Layout, Surface};
use hebi::source::{ByteSource, Cancellation, MemorySource};
use std::{cell::RefCell, collections::BTreeMap, panic::catch_unwind};

const VERSION: u32 = 1;

#[repr(C)]
#[derive(Default)]
pub struct Buffer {
    lease: u64,
    data: *const u8,
    length: usize,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Default)]
struct Registry {
    next: u64,
    views: BTreeMap<u64, MemorySource>,
    leases: BTreeMap<u64, Box<[u8]>>,
}

impl Registry {
    fn id(&mut self) -> Option<u64> {
        self.next = self.next.checked_add(1)?;
        Some(self.next)
    }

    fn get(&mut self, view: u64, resource: u32) -> Option<Buffer> {
        let source = self.views.get(&view)?;
        let (data, width, height, stride) = match resource {
            1 => (
                source
                    .read(0..source.size(), &Cancellation::default())
                    .ok()?
                    .into_boxed_slice(),
                0,
                0,
                0,
            ),
            2 => {
                let layout = Layout {
                    width: 2,
                    height: 2,
                    stride: 8,
                    format: Format::Rgba8,
                };
                let mut surface =
                    Surface::new(layout, vec![0; layout.byte_len().ok()?].into()).ok()?;
                surface
                    .fill(
                        &[[0., 0.], [2., 0.], [2., 2.], [0., 2.]],
                        Affine::IDENTITY,
                        [0..1, 0..2],
                        [20, 90, 160, 255],
                    )
                    .ok()?;
                (
                    surface.into_bytes(),
                    layout.width,
                    layout.height,
                    layout.stride as u32,
                )
            }
            _ => return None,
        };
        let lease = self.id()?;
        let buffer = Buffer {
            lease,
            data: data.as_ptr(),
            length: data.len(),
            width,
            height,
            stride,
        };
        self.leases.insert(lease, data);
        Some(buffer)
    }
}

thread_local! {
    static HOST: RefCell<Registry> = RefCell::default();
}

fn guarded<T: Default>(f: impl FnOnce(&mut Registry) -> T + std::panic::UnwindSafe) -> T {
    catch_unwind(|| HOST.with(|host| f(&mut host.borrow_mut()))).unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_open(version: u32) -> u64 {
    if version != VERSION {
        return 0;
    }
    guarded(|host| {
        let Some(id) = host.id() else { return 0 };
        let Ok(exe) = std::env::current_exe() else {
            return 0;
        };
        let Ok(source) = MemorySource::from_file(
            exe.with_file_name("chapter.html"),
            4096,
            &Cancellation::default(),
        ) else {
            return 0;
        };
        host.views.insert(id, source);
        id
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_read(view: u64, resource: u32) -> Buffer {
    guarded(|host| host.get(view, resource).unwrap_or_default())
}

/// UTF-16 offsets into the first text node of the fixed chapter paragraph.
#[repr(C)]
#[derive(Default)]
pub struct Anchor {
    start: u32,
    end: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_anchor(view: u64) -> Anchor {
    guarded(|host| {
        let source = host.views.get(&view)?;
        let bytes = source
            .read(0..source.size(), &Cancellation::default())
            .ok()?;
        let text = std::str::from_utf8(&bytes)
            .ok()?
            .split_once("<p id='p'>")?
            .1;
        let prefix = text.split_once("anchor")?.0;
        let start = u32::try_from(prefix.encode_utf16().count()).ok()?;
        Some(Anchor {
            start,
            end: start + 6,
        })
    })
    .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_close(view: u64) -> bool {
    guarded(|host| host.views.remove(&view).is_some())
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_release(lease: u64) -> bool {
    guarded(|host| host.leases.remove(&lease).is_some())
}

#[unsafe(no_mangle)]
pub extern "C" fn hebi_outstanding() -> usize {
    guarded(|host| host.leases.len() + host.views.len())
}
