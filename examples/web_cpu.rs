//! WASM worker probe. The worker borrows one rendered tile until release.
use hebi::raster::{Affine, Format, Layout, Surface};
use std::cell::RefCell;

thread_local! {
    static TILE: RefCell<Option<Surface>> = const { RefCell::new(None) };
}

const LAYOUT: Layout = Layout {
    width: 64,
    height: 32,
    stride: 256,
    format: Format::Rgba8,
};

// SAFETY: Each exported name is unique to this standalone example module.
#[unsafe(no_mangle)]
pub extern "C" fn hebi_render(row: u32) -> *const u8 {
    TILE.with_borrow_mut(|slot| {
        if slot.is_some() || row > 1 {
            return std::ptr::null();
        }
        let mut tile = Surface::new(LAYOUT, vec![0; LAYOUT.byte_len().unwrap()].into()).unwrap();
        tile.fill(
            &[[8., 8.], [56., 8.], [56., 56.], [8., 56.]],
            Affine([1., 0., 0., 1., 0., -32. * f64::from(row)]),
            [0..64, 0..32],
            [17, 85, 204, 255],
        )
        .unwrap();
        slot.insert(tile).bytes().as_ptr()
    })
}

// SAFETY: The export uses no input pointers and reports only the active tile.
#[unsafe(no_mangle)]
pub extern "C" fn hebi_bytes() -> usize {
    TILE.with_borrow(|slot| slot.as_ref().map_or(0, |tile| tile.bytes().len()))
}

// SAFETY: This unique export drops only the module's own allocation.
#[unsafe(no_mangle)]
pub extern "C" fn hebi_release() -> bool {
    TILE.with_borrow_mut(|slot| slot.take().is_some())
}

fn main() {}
