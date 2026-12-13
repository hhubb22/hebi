//! One-page protected preview. Keep the decoded tile on the executor until
//! the host requests presentation. No public journal or text layer is opened.
use super::{Command, Result, error};
use crate::{receive, reply};
use hebi::{
    access::{AccessError, Destination, Grant, Operation, Policy, Provider},
    pdf::{
        Bootstrap,
        graphics::{Viewport, glyphs::Extraction},
        standard::Credential,
    },
    session::{Event, InstanceId, Notice, Outcome, Session},
    source::{Cancellation, MemorySource},
};
use serde_json::json;
use zeroize::Zeroizing;

struct LocalGrant;

impl Provider for LocalGrant {
    fn authorize(&mut self, _: InstanceId, source: u64) -> std::result::Result<Grant, AccessError> {
        Ok(Grant {
            domain: source,
            expires_at: u64::MAX,
            permissions: vec![Operation::Read, Operation::Index],
            ocr_regions: vec![],
        })
    }
}

pub async fn protected(bytes: Vec<u8>) -> Result<()> {
    let source = MemorySource::new(bytes);
    let cancel = Cancellation::default();
    let mut session = Session::default();
    let probe = session.step(Event::Open { source: 1 }).effect.unwrap();
    let pdf = Bootstrap::open(&source, &cancel, Default::default()).map_err(error)?;
    if !pdf.encrypted() {
        return Err("not protected".into());
    }
    let locked = session.step(Event::Complete(probe.id, Outcome::Protected));
    let (Command::Unlock { owner }, input) = receive(
        json!({"locked":locked.notice == Some(Notice::Locked)}),
        vec![],
    )
    .await
    else {
        return Err("locked".into());
    };
    let pending = {
        let input = Zeroizing::new(input);
        let value = std::str::from_utf8(&input).map_err(|_| "invalid input")?;
        let credential = if owner {
            Credential::Owner(value)
        } else {
            Credential::User(value)
        };
        let effect = session.step(Event::Unlock).effect.unwrap();
        pdf.request_access(effect, &mut LocalGrant, credential, &cancel)
            .map_err(error)?
    };
    let permissions = vec![Operation::Read, Operation::Index];
    let policy = Policy {
        build: permissions.clone(),
        host: permissions.clone(),
        publication: permissions.clone(),
        user: permissions,
    };
    let (output, grant) =
        pending.complete(0, policy, |event| Ok::<_, String>(session.step(event)))?;
    let grant = grant.map_err(error)?;
    let can_index = grant.lease().check(&session, 0, Operation::Index).is_ok();
    let decoded = grant
        .decode(&session, 0, |pdf| -> Result<_> {
            let page = pdf
                .page_tree(&cancel)
                .map_err(error)?
                .page(0, &cancel)
                .map_err(error)?;
            let (viewport, [width, height]) =
                Viewport::bounded(&page, 1., 1., Viewport::MAX_EDGE, Viewport::MAX_PIXELS)
                    .map_err(|e| match e {
                        hebi::pdf::Error::Limit => "pixel limit".into(),
                        other => error(other),
                    })?;
            let (list, _) = pdf
                .glyphs(&page, Extraction::Denied, &cancel)
                .map_err(error)?;
            let prepared = pdf.prepare_page(&page, list, &cancel).map_err(error)?;
            let (pixels, _) = prepared
                .render_rgba8(&viewport, [width, height], 256, &cancel)
                .map_err(error)?;
            let title = if can_index {
                pdf.document_info(&cancel)
                    .map_err(error)?
                    .and_then(|i| i.title)
            } else {
                None
            };
            Ok((width, height, pixels, title))
        })
        .map_err(error)?;
    let load = output.effect.ok_or("missing root")?;
    if session
        .step(Event::Complete(load.id, Outcome::RootReady))
        .notice
        != Some(Notice::Ready)
    {
        return Err("stale preview".into());
    }
    let mut words = vec![];
    let indexed = grant
        .lease()
        .deliver(&session, 0, &decoded, Destination::Index, |item| {
            if let Ok((_, _, _, Some(title))) = item {
                words.extend(title.text.split_whitespace().map(str::to_lowercase));
            }
        })
        .is_ok();
    let mut grant = Some(grant);
    let mut tile = Some(decoded);
    let mut message = json!({"indexed":indexed,"words":words.len()});
    let mut bytes = vec![];
    loop {
        let (command, _) = receive(message, bytes).await;
        bytes = vec![];
        match command {
            Command::Present => {
                message = json!({"stale":true});
                if let (Some(pdf), Some(item)) = (&grant, tile.take()) {
                    pdf.lease()
                        .deliver(
                            &session,
                            0,
                            &item,
                            Destination::Display,
                            |frame| match frame {
                                Ok((width, height, pixels, _)) => {
                                    message = json!({"width":width,"height":height});
                                    bytes.extend_from_slice(pixels);
                                }
                                Err(e) => message = json!({"error":e}),
                            },
                        )
                        .map_err(error)?;
                }
            }
            Command::Revoke => {
                if let Some(pdf) = grant.take() {
                    let _ = session.step(pdf.revoke());
                }
                words.clear();
                tile = None;
                message = json!({"locked":session.state() == hebi::session::State::Locked,"words":words.len()});
            }
            Command::Close => {
                let close = session.step(Event::Close);
                reply(json!({"closed":close.notice == Some(Notice::Closed)}), &[]);
                return Ok(());
            }
            _ => return Err("invalid preview command".into()),
        }
    }
}
