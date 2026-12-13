use hebi::access::{Operation::*, *};
use hebi::session::{Effect, Event, InstanceId, Notice, Outcome, Output, Session, State};

const CROP: Region = Region {
    page: 2,
    raster: 8,
    x: 1,
    y: 1,
    width: 2,
    height: 2,
};
const ALL: [Operation; 4] = [Read, Index, Ocr, Script];

fn policy() -> Policy {
    Policy {
        build: ALL.to_vec(),
        host: ALL.to_vec(),
        publication: ALL.to_vec(),
        user: vec![Read, Index, Ocr],
    }
}

fn grant() -> Grant {
    Grant {
        domain: 3,
        expires_at: 10,
        permissions: ALL.to_vec(),
        ocr_regions: vec![CROP],
    }
}

struct MockProvider(Option<Result<Grant, AccessError>>);
impl Provider for MockProvider {
    fn authorize(&mut self, _: InstanceId, source: u64) -> Result<Grant, AccessError> {
        assert_eq!(source, 7);
        self.0.take().unwrap()
    }
}

fn open(s: &mut Session) {
    let probe = s.step(Event::Open { source: 7 }).effect.unwrap();
    assert_eq!(
        s.step(Event::Complete(probe.id, Outcome::Protected)).notice,
        Some(Notice::Locked)
    );
}

fn request(effect: Effect, answer: Result<Grant, AccessError>) -> Reply {
    Reply::request(effect, &mut MockProvider(Some(answer))).unwrap()
}

fn apply(
    s: &mut Session,
    reply: Reply,
    now: u64,
    policy: Policy,
) -> (Output, Result<AccessLease, AccessError>) {
    reply
        .complete(now, policy, |event| Ok::<_, ()>(s.step(event)))
        .unwrap()
}

fn unlock(s: &mut Session, policy: Policy, grant: Grant) -> AccessLease {
    let reply = request(s.step(Event::Unlock).effect.unwrap(), Ok(grant));
    let (output, lease) = apply(s, reply, 1, policy);
    let load = output.effect.unwrap();
    assert_eq!(
        s.step(Event::Complete(load.id, Outcome::RootReady)).notice,
        Some(Notice::Ready)
    );
    lease.unwrap()
}

#[test]
fn rejected_expired_and_duplicate_provider_replies_do_not_unlock() {
    let mut s = Session::default();
    open(&mut s);
    for (answer, expected) in [
        (Err(AccessError::Denied), AccessError::Denied),
        (Ok(grant()), AccessError::Expired),
    ] {
        let reply = request(s.step(Event::Unlock).effect.unwrap(), answer);
        let (output, result) = apply(&mut s, reply, 10, policy());
        assert_eq!(result.err(), Some(expected));
        assert!(output.effect.is_none());
        assert_eq!(s.state(), State::Locked);
    }
    let effect = s.step(Event::Unlock).effect.unwrap();
    let (_, lease) = apply(&mut s, request(effect, Ok(grant())), 1, policy());
    assert!(lease.is_ok());
    let (_, late) = apply(&mut s, request(effect, Ok(grant())), 1, policy());
    assert_eq!(late.err(), Some(AccessError::Stale));
}

#[test]
fn in_flight_data_cannot_cross_revocation_or_reauthorization() {
    let mut s = Session::default();
    open(&mut s);
    let mut lease = unlock(&mut s, policy(), grant());
    let item = lease.decode(&s, 1, || 42).unwrap();
    let mut commits = Vec::new();
    let revoke = lease.revoke();
    for sink in [Destination::Display, Destination::Index] {
        assert_eq!(
            lease.deliver(&s, 2, &item, sink, |v| commits.push(*v)),
            Err(AccessError::Revoked)
        );
    }
    assert_eq!(s.step(revoke).notice, Some(Notice::Locked));
    let next = unlock(&mut s, policy(), grant());
    for sink in [Destination::Display, Destination::Index] {
        assert_eq!(
            next.deliver(&s, 3, &item, sink, |v| commits.push(*v)),
            Err(AccessError::Stale)
        );
    }
    assert!(commits.is_empty());
    let current = next.decode(&s, 3, || 43).unwrap();
    next.deliver(&s, 3, &current, Destination::Display, |v| commits.push(*v))
        .unwrap();
    assert_eq!(commits, [43]);
    assert_eq!(s.step(Event::Close).notice, Some(Notice::Closed));
    open(&mut s);
    let reopened = unlock(&mut s, policy(), grant());
    assert_eq!(
        reopened.deliver(&s, 4, &item, Destination::Index, |_| panic!()),
        Err(AccessError::Stale)
    );
}

#[test]
fn expiration_blocks_commit_even_if_timer_is_late() {
    let mut s = Session::default();
    open(&mut s);
    let mut lease = unlock(&mut s, policy(), grant());
    let data = lease.decode(&s, 9, || 42).unwrap();
    assert_eq!(
        lease.deliver(
            &s,
            lease.expires_at(),
            &data,
            Destination::Display,
            |_| panic!()
        ),
        Err(AccessError::Expired)
    );
    assert_eq!(s.step(lease.revoke()).notice, Some(Notice::Locked));
}

#[derive(Default)]
struct Sandbox {
    verified: bool,
    starts: usize,
}
impl ScriptHost for Sandbox {
    fn isolation(&self) -> Isolation {
        Isolation {
            unique_origin: true,
            network_blocked: self.verified,
            ephemeral_storage: true,
        }
    }
    fn start(&mut self, scope: Scope, resource: u64) -> Result<(), AccessError> {
        assert_eq!((scope.domain, resource), (3, 12));
        self.starts += 1;
        Ok(())
    }
}

#[test]
fn scripts_require_opt_in_and_verified_isolation() {
    let mut s = Session::default();
    open(&mut s);
    let mut sandbox = Sandbox::default();
    let mut lease = unlock(&mut s, policy(), grant());
    assert_eq!(
        lease.start_script(&s, 1, &mut sandbox, 12),
        Ok(ScriptMode::Static(AccessError::DisabledByUser))
    );
    assert_eq!(s.step(lease.revoke()).notice, Some(Notice::Locked));
    let mut p = policy();
    p.user.push(Script);
    let lease = unlock(&mut s, p, grant());
    assert_eq!(
        lease.start_script(&s, 2, &mut sandbox, 12),
        Ok(ScriptMode::Static(AccessError::UnverifiedIsolation))
    );
    assert_eq!(sandbox.starts, 0);
    sandbox.verified = true;
    assert_eq!(
        lease.start_script(&s, 3, &mut sandbox, 12),
        Ok(ScriptMode::Isolated)
    );
    assert_eq!(sandbox.starts, 1);
}

#[test]
fn capabilities_are_independent_and_can_only_be_narrowed() {
    let mut s = Session::default();
    open(&mut s);
    let mut p = policy();
    p.host.retain(|&op| op != Ocr);
    let mut g = grant();
    g.permissions.retain(|&op| op != Index);
    let lease = unlock(&mut s, p, g);
    assert_eq!(
        lease.check(&s, 1, Ocr),
        Err(AccessError::MissingHostSupport)
    );
    assert_eq!(lease.check(&s, 1, Copy), Err(AccessError::Denied));
    let item = lease.decode(&s, 1, || 42).unwrap();
    assert_eq!(
        lease.deliver(&s, 1, &item, Destination::Index, |_| panic!()),
        Err(AccessError::Denied)
    );
    lease
        .deliver(&s, 1, &item, Destination::Display, |v| assert_eq!(*v, 42))
        .unwrap();
}

fn finish<T>(job: impl Future<Output = T>) -> T {
    use std::task::{Context, Poll, Waker};
    let mut context = Context::from_waker(Waker::noop());
    let Poll::Ready(output) = std::pin::pin!(job).poll(&mut context) else {
        panic!("mock worker must complete on first poll")
    };
    output
}

struct LocalModel(usize);
impl OfflineOcr for LocalModel {
    type Output = &'static str;
    type Job = std::future::Ready<Result<Self::Output, AccessError>>;
    fn submit(&mut self, input: OcrInput) -> Self::Job {
        self.0 += 1;
        assert_eq!(input.region, CROP);
        assert_eq!(input.pixels, [5, 6, 9, 10]);
        std::future::ready(Ok("text"))
    }
}

#[test]
fn only_approved_crop_reaches_ocr_and_result_needs_a_live_lease() {
    let mut s = Session::default();
    open(&mut s);
    let mut g = grant();
    let overflow = Region {
        x: usize::MAX,
        ..CROP
    };
    g.ocr_regions.push(overflow);
    let mut lease = unlock(&mut s, policy(), g);
    let page = lease
        .decode(&s, 1, || GrayPage {
            page: 2,
            raster: 8,
            width: 4,
            height: 3,
            pixels: (0..12).collect(),
        })
        .unwrap();
    let mut local = LocalModel(0);
    for region in [
        Region { page: 3, ..CROP },
        Region { x: 0, ..CROP },
        Region { raster: 9, ..CROP },
    ] {
        assert_eq!(
            lease.recognize(&s, 1, &page, region, &mut local).err(),
            Some(AccessError::Denied)
        );
    }
    assert_eq!(
        lease.recognize(&s, 1, &page, overflow, &mut local).err(),
        Some(AccessError::InvalidRegion)
    );
    let text = finish(lease.recognize(&s, 2, &page, CROP, &mut local).unwrap()).unwrap();
    assert_eq!(local.0, 1);
    lease
        .deliver(&s, 2, &text, Destination::Index, |v| assert_eq!(*v, "text"))
        .unwrap();
    let in_flight = lease.recognize(&s, 2, &page, CROP, &mut local).unwrap();
    assert_eq!(s.step(lease.revoke()).notice, Some(Notice::Locked));
    let late = finish(in_flight).unwrap();
    assert_eq!(
        lease.deliver(&s, 3, &late, Destination::Index, |_| panic!()),
        Err(AccessError::Revoked)
    );
}

struct RecordingOcr(Vec<Region>);
impl OfflineOcr for RecordingOcr {
    type Output = Region;
    type Job = std::future::Ready<Result<Self::Output, AccessError>>;
    fn submit(&mut self, input: OcrInput) -> Self::Job {
        self.0.push(input.region);
        std::future::ready(Ok(input.region))
    }
}

#[test]
fn empty_ocr_regions_rejects_all_requests() {
    let mut s = Session::default();
    open(&mut s);
    let mut g = grant();
    g.ocr_regions.clear();
    let lease = unlock(&mut s, policy(), g);
    let page = lease
        .decode(&s, 1, || GrayPage {
            page: 2,
            raster: 8,
            width: 4,
            height: 3,
            pixels: (0..12).collect(),
        })
        .unwrap();
    let mut ocr = RecordingOcr(Vec::new());
    assert_eq!(
        lease.recognize(&s, 1, &page, CROP, &mut ocr).err(),
        Some(AccessError::Denied)
    );
    assert!(ocr.0.is_empty());
}

#[test]
fn duplicate_ocr_regions_in_grant_still_authorize_exact_match() {
    let mut s = Session::default();
    open(&mut s);
    let mut g = grant();
    g.ocr_regions = vec![CROP, CROP, CROP];
    let lease = unlock(&mut s, policy(), g);
    let page = lease
        .decode(&s, 1, || GrayPage {
            page: 2,
            raster: 8,
            width: 4,
            height: 3,
            pixels: (0..12).collect(),
        })
        .unwrap();
    let mut local = LocalModel(0);
    let text = finish(lease.recognize(&s, 2, &page, CROP, &mut local).unwrap()).unwrap();
    assert_eq!(local.0, 1);
    lease
        .deliver(&s, 2, &text, Destination::Index, |v| assert_eq!(*v, "text"))
        .unwrap();
    assert_eq!(
        lease
            .recognize(&s, 2, &page, Region { x: 0, ..CROP }, &mut local)
            .err(),
        Some(AccessError::Denied)
    );
}

#[test]
fn many_distinct_ocr_regions_authorize_and_reject_accurately() {
    let mut s = Session::default();
    open(&mut s);
    let count = 512usize;
    let regions: Vec<Region> = (0..count)
        .map(|i| Region {
            page: 2,
            raster: 8,
            x: i,
            y: 0,
            width: 1,
            height: 1,
        })
        .collect();
    let out_of_bounds = Region {
        page: 2,
        raster: 8,
        x: count,
        y: 0,
        width: 1,
        height: 1,
    };
    let mut g = grant();
    g.ocr_regions = regions.clone();
    g.ocr_regions.push(out_of_bounds);
    let lease = unlock(&mut s, policy(), g);
    let page = lease
        .decode(&s, 1, || GrayPage {
            page: 2,
            raster: 8,
            width: count,
            height: 1,
            pixels: vec![7u8; count],
        })
        .unwrap();
    let mut ocr = RecordingOcr(Vec::new());
    for &region in &regions {
        let matched = finish(lease.recognize(&s, 2, &page, region, &mut ocr).unwrap()).unwrap();
        lease
            .deliver(&s, 2, &matched, Destination::Index, |v| {
                assert_eq!(*v, region)
            })
            .unwrap();
    }
    assert_eq!(ocr.0.len(), count);
    assert_eq!(
        lease
            .recognize(
                &s,
                2,
                &page,
                Region {
                    page: 2,
                    raster: 8,
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 1,
                },
                &mut ocr,
            )
            .err(),
        Some(AccessError::Denied)
    );
    assert_eq!(
        lease.recognize(&s, 2, &page, out_of_bounds, &mut ocr).err(),
        Some(AccessError::InvalidRegion)
    );
}
