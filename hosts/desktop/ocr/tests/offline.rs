use futures_executor::block_on;
use hebi::access::{Operation::*, *};
use hebi::locator::{Identity, Revision};
use hebi::raster::Affine;
use hebi::session::{Event, InstanceId, Notice, Outcome, Session};
use hebi_desktop_ocr::{DesktopOcr, Raster};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "offline/pdf.rs"]
mod pdf;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fixtures/ocr");
const REVISION: &str = "4acd40ab10ff3f48a846b2a7e8f21eecfdb75eb54908bf153dec1f760426ba0b";

struct Fixture {
    file: &'static str,
    size: (usize, usize),
    crop: Region,
    dpi: u16,
    page_digest: &'static str,
    crop_digest: &'static str,
    // Transcription and approximate word centers in full raster pixels.
    lines: &'static [&'static [(&'static str, usize, usize)]],
}

const SCAN: Fixture = Fixture {
    file: "scan.gray",
    size: (1152, 256),
    crop: Region {
        page: 3,
        raster: 13,
        x: 48,
        y: 36,
        width: 1056,
        height: 184,
    },
    dpi: 288,
    page_digest: "5b1061a2e99499d71c766a7273fce56dbeb7d4bef024967f17abb39a2a97829d",
    crop_digest: "0c72e01c3136904461732c9718c70a7471a2058380037cc95c94db7a7fdbcc68",
    lines: &[
        &[
            ("PRESIDENT", 250, 98),
            ("OF", 450, 98),
            ("THE", 560, 98),
            ("UNITED", 735, 98),
            ("STATES.", 955, 98),
        ],
        &[("EXECUTIVE", 720, 175), ("ORDER", 930, 175)],
    ],
};

const MIXED: Fixture = Fixture {
    file: "mixed.gray",
    size: (736, 144),
    crop: Region {
        page: 4,
        raster: 14,
        x: 28,
        y: 64,
        width: 680,
        height: 60,
    },
    dpi: 144,
    page_digest: "389be0f6028efd73efdfa81e232f365ba67fc10de4c7d31e9a8e42095801e143",
    crop_digest: "25af48e920eedef48c4c907433a7c4042bcd7bebc48950874324fb59a9dab1f3",
    lines: &[&[
        ("Washington,", 155, 95),
        ("Saturday,", 345, 95),
        ("March", 490, 95),
        ("14,", 580, 95),
        ("1936", 650, 95),
    ]],
};

fn runtime() -> PathBuf {
    std::env::var_os("HEBI_OCR_ROOT")
        .expect("install the runtime per docs/desktop-ocr.md")
        .into()
}

struct Controls<'a> {
    fixture: &'a Fixture,
    permissions: Vec<Operation>,
}

impl Provider for Controls<'_> {
    fn authorize(&mut self, _: InstanceId, source: u64) -> Result<Grant, AccessError> {
        assert_eq!(source, 1);
        Ok(Grant {
            domain: 1,
            expires_at: 100,
            permissions: self.permissions.clone(),
            ocr_regions: vec![self.fixture.crop],
        })
    }
}

impl Fixture {
    fn grant(&self, s: &mut Session, permissions: &[Operation]) -> AccessLease {
        let probe = s.step(Event::Open { source: 1 }).effect.unwrap();
        let locked = s.step(Event::Complete(probe.id, Outcome::Protected));
        assert_eq!(locked.notice, Some(Notice::Locked));
        let mut controls = Controls {
            fixture: self,
            permissions: permissions.to_vec(),
        };
        let reply = Reply::request(s.step(Event::Unlock).effect.unwrap(), &mut controls).unwrap();
        let all = vec![Read, Ocr, Index];
        let policy = Policy {
            build: all.clone(),
            host: all.clone(),
            publication: all.clone(),
            user: all,
        };
        let (output, lease) = reply
            .complete(1, policy, |ev| Ok::<_, ()>(s.step(ev)))
            .unwrap();
        let lease = lease.unwrap();
        let ready = s.step(Event::Complete(
            output.effect.unwrap().id,
            Outcome::RootReady,
        ));
        assert_eq!(ready.notice, Some(Notice::Ready));
        lease
    }

    fn open(&self, permissions: &[Operation]) -> (Session, AccessLease, Protected<GrayPage>) {
        let mut s = Session::default();
        let lease = self.grant(&mut s, permissions);
        let page = lease
            .decode(&s, 1, || {
                let pixels = std::fs::read(Path::new(FIXTURES).join(self.file)).unwrap();
                assert_eq!(format!("{:x}", Sha256::digest(&pixels)), self.page_digest);
                GrayPage {
                    page: self.crop.page,
                    raster: self.crop.raster,
                    width: self.size.0,
                    height: self.size.1,
                    pixels,
                }
            })
            .unwrap();
        (s, lease, page)
    }

    fn raster(&self) -> Raster {
        let scale = self.dpi as f64 / 72.;
        Raster {
            identity: Identity {
                document_id: "controls.pdf".into(),
                revision: Revision::Stable(REVISION.into()),
            },
            page: self.crop.page,
            raster: self.crop.raster,
            dpi: self.dpi,
            page_to_pixels: Affine([scale, 0., 0., -scale, 0., self.size.1 as f64]),
        }
    }
}

#[test]
fn real_scan_and_mixed_crops() {
    let pdf = std::fs::read(Path::new(FIXTURES).join("controls.pdf")).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(pdf)), REVISION);
    let mut executor = DesktopOcr::new(runtime(), SCAN.raster(), 200_000);
    for fixture in [&SCAN, &MIXED] {
        let (s, lease, page) = fixture.open(&[Read, Ocr, Index]);
        executor.raster = fixture.raster();
        let work = executor
            .recognize(&lease, &s, 2, &page, fixture.crop)
            .unwrap();
        let output = block_on(work).unwrap();
        lease
            .deliver(&s, 3, &output, Destination::Index, |result| {
                assert_eq!(result.raster, fixture.raster());
                assert_eq!(result.crop, fixture.crop);
                assert_eq!(result.engine, "Tesseract 5.3.4 (5.3.4-1build5)");
                assert_eq!(result.language, "eng");
                assert_eq!(
                    result.model_sha256,
                    "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2"
                );
                let digest: String = result
                    .pixels_sha256
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect();
                assert_eq!(digest, fixture.crop_digest);
                println!(
                    "{} {} {}dpi crop={digest}",
                    fixture.file, result.engine, result.raster.dpi
                );
                let mut words = result.words.iter();
                for (line, labels) in fixture.lines.iter().enumerate() {
                    for (index, &(text, cx, cy)) in labels.iter().enumerate() {
                        let word = words.next().expect("missing word");
                        let r = word.region;
                        println!(
                            "{:?} {} {r:?} {:.2}",
                            word.order, word.text, word.confidence
                        );
                        assert_eq!(word.text, text);
                        assert_eq!(word.order, [1, 1, line as u32 + 1, index as u32 + 1]);
                        assert_eq!((r.page, r.raster), (fixture.crop.page, fixture.crop.raster));
                        assert!((r.x + r.width / 2).abs_diff(cx) <= 8);
                        assert!((r.y + r.height / 2).abs_diff(cy) <= 8);
                        assert!((0.0..=100.0).contains(&word.confidence));
                    }
                }
                assert!(
                    words.next().is_none(),
                    "unexpected text, e.g. native heading"
                );
            })
            .unwrap();
    }
}

#[test]
fn denied_or_over_budget_before_launch_and_no_runtime_fallback() {
    let (s, lease, page) = MIXED.open(&[Read, Index]);
    let mut executor = DesktopOcr::new(runtime(), MIXED.raster(), 200_000);
    let crop = MIXED.crop;
    assert_eq!(
        executor.recognize(&lease, &s, 2, &page, crop).err(),
        Some(AccessError::Denied)
    );
    let (s, lease, page) = MIXED.open(&[Read, Ocr]);
    let heading = Region { y: 0, ..crop };
    assert_eq!(
        executor.recognize(&lease, &s, 2, &page, heading).err(),
        Some(AccessError::Denied)
    );
    let mut small = DesktopOcr::new(runtime(), MIXED.raster(), crop.width * crop.height - 1);
    assert_eq!(
        small.recognize(&lease, &s, 2, &page, crop).err(),
        Some(AccessError::OverBudget)
    );
    let mut missing = DesktopOcr::new(runtime().join("absent"), MIXED.raster(), 200_000);
    let work = missing.recognize(&lease, &s, 2, &page, crop).unwrap();
    assert_eq!(block_on(work).err(), Some(AccessError::MissingHostSupport));
    let output = block_on(executor.recognize(&lease, &s, 2, &page, crop).unwrap()).unwrap();
    assert_eq!(
        lease.deliver(&s, 3, &output, Destination::Index, |_| panic!()),
        Err(AccessError::Denied)
    );
}

#[test]
fn revoked_while_real_recognition_is_outstanding() {
    let (mut s, mut lease, page) = SCAN.open(&[Read, Ocr, Index]);
    let mut executor = DesktopOcr::new(runtime(), SCAN.raster(), 200_000);
    let work = executor.recognize(&lease, &s, 2, &page, SCAN.crop).unwrap();
    assert_eq!(s.step(lease.revoke()).notice, Some(Notice::Locked));
    let late = block_on(work).unwrap();
    assert_eq!(
        lease.deliver(&s, 3, &late, Destination::Index, |_| panic!()),
        Err(AccessError::Revoked)
    );
}

fn wait_running(executor: &DesktopOcr) {
    let start = Instant::now();
    while !executor.running() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "no engine started"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn foreground_cancels_a_running_child_and_does_not_queue_more_work() {
    let (s, lease, page) = SCAN.open(&[Read, Ocr, Index]);
    let mut executor = DesktopOcr::new(runtime(), SCAN.raster(), 200_000);
    let work = executor.recognize(&lease, &s, 2, &page, SCAN.crop).unwrap();
    assert_eq!(
        executor.recognize(&lease, &s, 2, &page, SCAN.crop).err(),
        Some(AccessError::OverBudget)
    );
    wait_running(&executor);
    executor.set_foreground(true);
    assert_eq!(
        executor.recognize(&lease, &s, 2, &page, SCAN.crop).err(),
        Some(AccessError::Stale)
    );
    assert_eq!(block_on(work).err(), Some(AccessError::Stale));
    assert!(!executor.running());
    executor.set_foreground(false);
    let retry = executor.recognize(&lease, &s, 3, &page, SCAN.crop).unwrap();
    block_on(retry).unwrap();
}
