use super::*;
use hebi::locator::{Anchor, Locator};
use hebi::pdf::{Bootstrap, Page, graphics::Viewport};
use hebi::raster::{Format, Layout, Surface};
use hebi::source::{Cancellation, MemorySource};
use hebi_desktop_ocr::pdf::{Access, PageSpec, PdfIndex, Query, Source};

const ALL: &[Operation] = &[Read, Ocr, Index];

fn controls() -> Vec<u8> {
    let bytes = std::fs::read(Path::new(FIXTURES).join("controls.pdf")).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), REVISION);
    bytes
}

fn live<'a>(session: &'a Session, lease: &'a AccessLease) -> Access<'a> {
    Access {
        session,
        lease,
        now: 2,
    }
}

fn render(
    f: &Fixture,
    access: Access<'_>,
    bytes: Vec<u8>,
) -> (Page, PdfIndex, Protected<GrayPage>) {
    let identity = Identity {
        document_id: "controls.pdf".into(),
        revision: Revision::Stable(format!("{:x}", Sha256::digest(&bytes))),
    };
    let source = MemorySource::new(bytes);
    let cancel = Cancellation::default();
    let pdf = Bootstrap::open(&source, &cancel, Default::default()).unwrap();
    let tree = pdf.page_tree(&cancel).unwrap();
    assert_eq!(tree.page_count(), 2);
    let page = tree.page((f.crop.page - 3) as usize, &cancel).unwrap();
    let spec = PageSpec {
        identity,
        raster: f.crop.raster,
        logical_dpi: f64::from(f.dpi) / 1.5,
        dpr: 1.5,
        max_pixels: f.size.0 * f.size.1,
    };
    let (index, pixels) = PdfIndex::render(access, &pdf, &page, spec, &cancel).unwrap();
    (page, index, pixels)
}

fn hits(index: &PdfIndex, access: Access<'_>, query: Query<'_>) -> Vec<Locator> {
    let mut result = Vec::new();
    index
        .lookup(access, query, |hit| result.push(hit.locator))
        .unwrap();
    result
}

// Independent ink labels: in each manually delimited word cell of the
// PDFium control, bound all Gray8 samples below 128. Edges are half open.
fn ink(pixels: &[u8], width: usize, [l, t, r, b]: [usize; 4]) -> [usize; 4] {
    let mut box_ = [r, b, l, t];
    for y in t..b {
        for x in l..r {
            if pixels[y * width + x] < 128 {
                box_[0] = box_[0].min(x);
                box_[1] = box_[1].min(y);
                box_[2] = box_[2].max(x + 1);
                box_[3] = box_[3].max(y + 1);
            }
        }
    }
    assert!(box_[0] < box_[2] && box_[1] < box_[3]);
    box_
}

fn check_page(f: &Fixture, rows: &[(usize, usize, &[usize])]) {
    let mut s = Session::default();
    let lease = f.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let bytes = controls();
    let start = Instant::now();
    let (page, mut index, pixels) = render(f, access, bytes);
    let render_time = start.elapsed();
    assert_eq!(index.raster(), &f.raster());
    lease
        .deliver(&s, 2, &pixels, Destination::Display, |gray| {
            assert_eq!((gray.width, gray.height), f.size);
            println!(
                "page={:?} Gray8={} SHA256={:x}",
                page.reference,
                gray.pixels.len(),
                Sha256::digest(&gray.pixels)
            );
        })
        .unwrap();
    let title = Query::Search("Native heading");
    let original = hits(&index, access, title);
    assert!(hits(&index, access, Query::Search(f.lines[0][0].0)).is_empty());
    let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
    let start = Instant::now();
    let work = index
        .recognize(&mut executor, access, &pixels, f.crop)
        .unwrap();
    let completion = block_on(work).unwrap();
    assert_eq!(executor.crop_bytes(), 0);
    let access = Access { now: 3, ..access };
    index.commit(&executor, access, completion).unwrap();
    let ocr_time = start.elapsed();
    assert!(!executor.occupied());
    assert_eq!(
        index
            .recognize(&mut executor, access, &pixels, f.crop)
            .err(),
        Some(AccessError::InvalidRegion)
    );
    drop(pixels);
    let display = Viewport::new(&page, 1., 2.).unwrap();
    let [width, height] = display.size().map(|n| n as u32);
    let layout = Layout {
        width,
        height,
        stride: width as usize,
        format: Format::Gray8,
    };
    let mut overlay = Surface::new(layout, vec![255; layout.byte_len().unwrap()].into()).unwrap();
    assert_eq!(hits(&index, access, title), original);
    if f.crop.page == MIXED.crop.page {
        assert_eq!(original.len(), 1);
        let Anchor::Pdf {
            start,
            end: Some(end),
        } = &original[0].anchor
        else {
            panic!()
        };
        assert_eq!(start.page, (4, 0));
        assert_eq!(start.glyph, Some(((6, 0), 0)));
        assert_eq!(end.glyph, Some(((6, 0), 14)));
        assert_eq!(start.quads.len(), 14);
        index
            .lookup(access, title, |hit| {
                assert!(matches!(hit.source, Source::Native));
                hit.highlight(&mut overlay, &display, [0, 0, 0, 255])
                    .unwrap();
            })
            .unwrap();
        assert_eq!(overlay.bytes()[40 * layout.stride + 32], 0);
        assert_eq!(
            hits(&index, access, Query::At([16., 52.])),
            hits(&index, access, Query::Search("N"))
        );
    } else {
        assert!(original.is_empty());
    }
    // Read the external reference only after Rust rendering and recognition.
    let reference = std::fs::read(Path::new(FIXTURES).join(f.file)).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&reference)), f.page_digest);
    assert_eq!(rows.len(), f.lines.len());
    let mut max_edge = 0;
    let mut max_center = 0.;
    let mut count = 0;
    for (line, (&labels, &(top, bottom, cuts))) in f.lines.iter().zip(rows).enumerate() {
        assert_eq!(cuts.len(), labels.len() + 1);
        for (i, &(text, cx, cy)) in labels.iter().enumerate() {
            let expected = ink(&reference, f.size.0, [cuts[i], top, cuts[i + 1], bottom]);
            let device = [cx as f64, cy as f64];
            let scale = f64::from(f.dpi) / 72.;
            let point = [device[0] / scale, (f.size.1 as f64 - device[1]) / scale];
            let clicked = hits(&index, access, Query::At(point));
            assert_eq!(clicked.len(), 1);
            let mut found = 0;
            index.lookup(access, Query::Search(text), |hit| {
                found += 1;
                assert_eq!(hit.locator, clicked[0]);
                assert_eq!(hit.locator.identity, f.raster().identity);
                let Source::Ocr { batch, word } = hit.source else {
                    panic!("expected OCR provenance");
                };
                if count == 0 {
                    assert_eq!(batch.crop, f.crop);
                    let total = f.lines.iter().map(|l| l.len()).sum::<usize>();
                    assert_eq!(batch.words.len(), total);
                    let sha = sha2::digest::Output::<Sha256>::from(batch.pixels_sha256);
                    assert_eq!(format!("{sha:x}"), f.crop_digest);
                    println!("{} {} SHA256={sha:x}", batch.engine, batch.language);
                }
                assert_eq!(word.text, text);
                assert_eq!(word.order, [1, 1, line as u32 + 1, i as u32 + 1]);
                let r = word.region;
                let actual = [r.x, r.y, r.x + r.width, r.y + r.height];
                let edge = actual.into_iter().zip(expected)
                    .map(|(a, b)| a.abs_diff(b)).max().unwrap();
                let dx = r.x as f64 + r.width as f64 / 2. - device[0];
                let dy = r.y as f64 + r.height as f64 / 2. - device[1];
                let center = dx.abs().max(dy.abs());
                println!(
                    "{text} {actual:?} ink={expected:?} error={edge}px center={center}px conf={:.2}",
                    word.confidence
                );
                max_edge = edge.max(max_edge);
                max_center = center.max(max_center);
                hit.highlight(&mut overlay, &display, [0, 0, 0, 255]).unwrap();
                let [x, y] = display.to_tile(point, [0, 0]);
                assert_eq!(overlay.bytes()[y as usize * layout.stride + x as usize], 0);
            }).unwrap();
            assert_eq!(found, 1);
            count += 1;
        }
    }
    assert!(hits(&index, access, Query::At([1., 1.])).is_empty());
    assert_eq!(overlay.bytes()[0], 255);
    println!(
        "{count} words max_edge={max_edge}px max_center={max_center}px render={render_time:?} ocr={ocr_time:?} crop={}B",
        f.crop.width * f.crop.height
    );
    assert!(max_edge <= 2 && max_center <= 8.);
    assert_eq!(
        index.lookup(Access { now: 100, ..access }, title, |_| panic!()),
        Err(AccessError::Expired)
    );
}

#[test]
fn scan() {
    check_page(
        &SCAN,
        &[
            (60, 125, &[88, 408, 493, 623, 845, 1070]),
            (148, 202, &[595, 850, 1010]),
        ],
    );
}

#[test]
fn mixed() {
    check_page(&MIXED, &[(72, 119, &[47, 263, 431, 550, 607, 694])]);
}

// Replace only the page and its image placement in an incremental update.
// Keep the real scan upright at the same pixel location for each rotation.
fn rotated(angle: u16, corner: &str, matrix: &str) -> Vec<u8> {
    let mut bytes = controls();
    bytes[..8].copy_from_slice(b"%PDF-1.7");
    let page = bytes.len();
    bytes.extend(format!("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 320] /CropBox [7 11 {corner}] /UserUnit 2 /Rotate {angle} /Contents 5 0 R /Resources << /XObject << /Scan 7 0 R >> >> >>\nendobj\n").bytes());
    let stream = bytes.len();
    let ops = format!("q {matrix} cm /Scan Do Q\n");
    bytes.extend(
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{ops}\nendstream\nendobj\n",
            ops.len()
        )
        .bytes(),
    );
    let xref = bytes.len();
    bytes.extend(format!("xref\n3 1\n{page:010} 00000 n \n5 1\n{stream:010} 00000 n \ntrailer\n<< /Size 10 /Root 1 0 R /Prev 93376 >>\nstartxref\n{xref}\n%%EOF\n").bytes());
    bytes
}

#[test]
fn projection_with_crop_unit_dpi_rotation_dpr_and_tile_offset() {
    let f = Fixture { dpi: 144, ..SCAN };
    for (angle, corner, matrix) in [
        (0, "295 75", "264 0 0 46 19 20"),
        (90, "71 299", "0 264 -46 0 62 23"),
        (180, "295 75", "-264 0 0 -46 283 66"),
        (270, "71 299", "0 -264 46 0 16 287"),
    ] {
        let mut s = Session::default();
        let lease = f.grant(&mut s, ALL);
        let access = live(&s, &lease);
        let (page, mut index, pixels) = render(&f, access, rotated(angle, corner, matrix));
        assert_eq!((page.rotation, page.user_unit), (angle, 2.));
        let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
        let work = index
            .recognize(&mut executor, access, &pixels, f.crop)
            .unwrap();
        drop(pixels);
        let access = Access { now: 3, ..access };
        index
            .commit(&executor, access, block_on(work).unwrap())
            .unwrap();
        let display = Viewport::new(&page, 1.3, 1.25).unwrap();
        let origin = [17, 12];
        let mut max_error = 0.;
        let mut corners = 0;
        for line in f.lines {
            for &(text, cx, cy) in *line {
                let local = [cx as f64 * 0.8125 - 17., cy as f64 * 0.8125 - 12.];
                let point = display.to_user(local, origin);
                index
                    .lookup(access, Query::At(point), |hit| {
                        let Source::Ocr { word, .. } = hit.source else {
                            panic!()
                        };
                        assert_eq!(word.text, text);
                        let Anchor::Pdf { start, end: None } = hit.locator.anchor else {
                            panic!()
                        };
                        assert_eq!(start.page, (3, 0));
                        assert!(start.glyph.is_none());
                        assert_eq!(start.quads.len(), 1);
                        let r = word.region;
                        let (l, t, bottom, right) = (r.x, r.y, r.y + r.height, r.x + r.width);
                        for ([x, y], actual) in [[l, bottom], [right, bottom], [right, t], [l, t]]
                            .into_iter()
                            .zip(start.quads[0])
                        {
                            // Independent page coordinates: origin (7,11), 4 px per unit.
                            let (u, v) = (x as f64 / 4., y as f64 / 4.);
                            let expected = match angle {
                                0 => [7. + u, 75. - v],
                                90 => [7. + v, 11. + u],
                                180 => [295. - u, 11. + v],
                                270 => [71. - v, 299. - u],
                                _ => unreachable!(),
                            };
                            assert_eq!(actual, expected);
                            // Round only on display. Compare to the expected device
                            // position, not the result of undoing the same matrix.
                            let [dx, dy] = display.to_tile(actual, origin).map(f64::round);
                            let error = (dx + 17. - 3.25 * u).hypot(dy + 12. - 3.25 * v);
                            let [a, b] = display.to_user([dx, dy], origin);
                            let back = (a - expected[0]).hypot(b - expected[1]) * 3.25;
                            assert!((error - back).abs() < 1e-9);
                            max_error = back.max(max_error);
                            corners += 1;
                        }
                    })
                    .unwrap();
            }
        }
        println!("rotation={angle} corners={corners} max_projection={max_error:.6}px");
        assert_eq!(corners, 28);
        assert!(max_error <= 1.);
    }
}

// Use a same-length change to preserve the cross-reference table.
fn edited(from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut bytes = controls();
    let start = bytes.windows(from.len()).position(|s| s == from).unwrap();
    bytes[start..start + from.len()].copy_from_slice(to);
    bytes
}

#[test]
fn exact_grant_and_missing_text_are_both_required_before_submit() {
    let crop = MIXED.crop;
    let mut s = Session::default();
    let lease = MIXED.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let (_, mut index, pixels) = render(&MIXED, access, controls());
    let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
    // Even a strict subset of an allowed scan is not a grant.
    let smaller = Region {
        width: crop.width - 1,
        ..crop
    };
    assert_eq!(
        index
            .recognize(&mut executor, access, &pixels, smaller)
            .err(),
        Some(AccessError::Denied)
    );
    assert!(!executor.occupied());
    assert_eq!(
        index
            .recognize(&mut executor, access, &pixels, Region { y: 0, ..crop })
            .err(),
        Some(AccessError::InvalidRegion)
    );
    assert!(!executor.occupied());
    // The image and grant still match, but a real native text layer now covers it.
    let mut s = Session::default();
    let lease = MIXED.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let (_, mut covered, pixels) = render(&MIXED, access, edited(b"14 48 Td", b"14 28 Td"));
    executor.raster = covered.raster().clone();
    assert_eq!(
        covered
            .recognize(&mut executor, access, &pixels, crop)
            .err(),
        Some(AccessError::InvalidRegion)
    );
    assert!(!executor.occupied());
    assert_eq!(executor.crop_bytes(), 0);
    assert_eq!(
        hits(&covered, access, Query::Search("Native heading")).len(),
        1
    );
}

#[test]
fn cancel_running_or_completed_then_reuse_the_slot() {
    let mut s = Session::default();
    let lease = SCAN.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let (_, mut index, pixels) = render(&SCAN, access, controls());
    let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
    let query = Query::Search("PRESIDENT");
    let work = index
        .recognize(&mut executor, access, &pixels, SCAN.crop)
        .unwrap();
    assert_eq!(executor.crop_bytes(), SCAN.crop.width * SCAN.crop.height);
    wait_running(&executor);
    executor.cancel();
    assert_eq!(block_on(work).err(), Some(AccessError::Stale));
    assert!(!executor.occupied());
    assert_eq!(executor.crop_bytes(), 0);
    let work = index
        .recognize(&mut executor, access, &pixels, SCAN.crop)
        .unwrap();
    let late = block_on(work).unwrap();
    assert!(executor.occupied() && !executor.running());
    assert_eq!(executor.crop_bytes(), 0);
    executor.cancel();
    assert_eq!(
        index.commit(&executor, access, late),
        Err(AccessError::Stale)
    );
    assert!(!executor.occupied());
    assert!(hits(&index, access, query).is_empty());
    let work = index
        .recognize(&mut executor, access, &pixels, SCAN.crop)
        .unwrap();
    drop(pixels);
    index
        .commit(&executor, access, block_on(work).unwrap())
        .unwrap();
    assert!(!executor.occupied());
    assert_eq!(hits(&index, access, query).len(), 1);
}

#[test]
fn page_turn_retirement_and_late_result_for_another_page() {
    let mut s = Session::default();
    let lease = SCAN.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let (_, mut index, pixels) = render(&SCAN, access, controls());
    let (_, mut next, _) = render(&MIXED, access, controls());
    let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
    let work = index
        .recognize(&mut executor, access, &pixels, SCAN.crop)
        .unwrap();
    wait_running(&executor);
    // Simulate a missed cancel: a successful old completion reaches the new page.
    executor.raster = next.raster().clone();
    let late = block_on(work).unwrap();
    assert_eq!(
        next.commit(&executor, access, late),
        Err(AccessError::Stale)
    );
    assert!(!executor.occupied());
    assert!(hits(&next, access, Query::Search("PRESIDENT")).is_empty());
    assert_eq!(
        hits(&next, access, Query::Search("Native heading")).len(),
        1
    );
    executor.raster = index.raster().clone();
    let work = index
        .recognize(&mut executor, access, &pixels, SCAN.crop)
        .unwrap();
    drop(pixels);
    wait_running(&executor);
    drop(index);
    assert_eq!(block_on(work).err(), Some(AccessError::Stale));
    assert!(!executor.occupied());
    assert_eq!(executor.crop_bytes(), 0);
}

#[test]
fn revoke_running_and_recheck_at_delivery() {
    let mut s = Session::default();
    let mut lease = MIXED.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let (_, mut index, pixels) = render(&MIXED, access, controls());
    let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
    let work = index
        .recognize(&mut executor, access, &pixels, MIXED.crop)
        .unwrap();
    drop(pixels);
    assert_eq!(executor.crop_bytes(), MIXED.crop.width * MIXED.crop.height);
    wait_running(&executor);
    assert_eq!(s.step(lease.revoke()).notice, Some(Notice::Locked));
    let late = block_on(work).unwrap();
    assert_eq!(executor.crop_bytes(), 0);
    let access = live(&s, &lease);
    assert_eq!(
        index.commit(&executor, access, late),
        Err(AccessError::Revoked)
    );
    assert_eq!(
        index.lookup(access, Query::Search("Native"), |_| panic!()),
        Err(AccessError::Revoked)
    );
    assert!(!executor.occupied());
}

#[test]
fn same_page_new_revision_and_reopened_instance_do_not_accept_late_words() {
    let mut s = Session::default();
    let lease = MIXED.grant(&mut s, ALL);
    let access = live(&s, &lease);
    let (_, mut index, pixels) = render(&MIXED, access, controls());
    let mut executor = DesktopOcr::new(runtime(), index.raster().clone(), 200_000);
    let query = Query::Search("Washington");
    let bytes = edited(b"Native heading", b"Edited heading");
    let revision = Revision::Stable(format!("{:x}", Sha256::digest(&bytes)));
    let work = index
        .recognize(&mut executor, access, &pixels, MIXED.crop)
        .unwrap();
    wait_running(&executor);
    executor.raster.identity.revision = revision.clone();
    assert_eq!(
        index.commit(&executor, access, block_on(work).unwrap()),
        Err(AccessError::Stale)
    );
    assert!(!executor.occupied());
    assert!(hits(&index, access, query).is_empty());
    executor.raster = index.raster().clone();
    let work = index
        .recognize(&mut executor, access, &pixels, MIXED.crop)
        .unwrap();
    drop(pixels);
    wait_running(&executor);
    let old = s.instance().unwrap();
    assert_eq!(
        s.step(Event::SourceChanged(old)).notice,
        Some(Notice::Stale)
    );
    assert_eq!(s.step(Event::Close).notice, Some(Notice::Closed));
    let lease = MIXED.grant(&mut s, ALL);
    assert_ne!(s.instance(), Some(old));
    let access = live(&s, &lease);
    let (_, next, _) = render(&MIXED, access, bytes);
    assert_eq!(next.raster().identity.revision, revision);
    // Even if the stale raster handle is still active, the new lease must reject it.
    assert_eq!(
        index.commit(&executor, access, block_on(work).unwrap()),
        Err(AccessError::Stale)
    );
    assert!(!executor.occupied());
    assert_eq!(executor.crop_bytes(), 0);
    assert_eq!(
        hits(&next, access, Query::Search("Edited heading")).len(),
        1
    );
    assert!(hits(&next, access, query).is_empty());
}
