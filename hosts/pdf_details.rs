//! Page metadata and source references shared by the host adapters.
use hebi::{
    pdf::{
        Bootstrap, Entry, ObjectRef, Page,
        graphics::{Operation, PreparedPage},
        text::{Outline, StructureKid},
    },
    source::Cancellation,
};
use serde_json::{Value, json};
use std::collections::HashMap;

fn destinations(items: Vec<Outline>, page: ObjectRef, out: &mut Vec<Value>) {
    for item in items {
        if let Some(xyz) = item.destination.and_then(|d| d.xyz)
            && xyz.page == page
        {
            out.push(json!({"outline":item.reference.0,"text":item.title.text,
                "xyz":[xyz.left,xyz.top,xyz.zoom]}));
        }
        destinations(item.children, page, out);
    }
}

pub(crate) fn details(
    pdf: &Bootstrap<'_>,
    page: &Page,
    prepared: &PreparedPage,
    cancel: &Cancellation,
) -> Result<Value, String> {
    let (major, minor) = pdf
        .page_tree(cancel)
        .map_err(|e| format!("{e:?}"))?
        .effective_version();
    // Malformed optional metadata must not suppress a readable page.
    let title = pdf
        .document_info(cancel)
        .ok()
        .flatten()
        .and_then(|i| i.title);
    let mut outline = vec![];
    if let Ok(items) = pdf.outlines(cancel) {
        destinations(items, page.reference, &mut outline);
    }
    let notes: Vec<_> = prepared
        .highlights()
        .iter()
        .map(|a| {
            json!({
                "annotation":a.reference.map(|r|r.0),"appearance":a.normal_appearance.map(|r|r.0),
                "text":a.contents.as_ref().map(|s|&s.text),"quads":a.quads,"rect":a.rect
            })
        })
        .collect();

    // Only attach text when the renderer resolved the marked content back
    // to this exact structure element through the parent tree.
    let mut labels = HashMap::new();
    if prepared
        .tasks()
        .iter()
        .any(|t| matches!(t.operation, Operation::Image { .. }) && t.state.marked.is_some())
        && let Some(tree) = pdf.structure_tree(cancel).map_err(|e| format!("{e:?}"))?
    {
        let mut stack = tree.children;
        while let Some(child) = stack.pop() {
            if let StructureKid::Element(e) = child {
                labels.insert(e.reference, (e.actual_text, e.alt));
                stack.extend(e.children);
            }
        }
    }
    let mut figures = vec![];
    let mut streams = vec![];
    let mut previous = None;
    for task in prepared.tasks() {
        if !task.state.visible {
            continue;
        }
        if previous != Some(task.stream) {
            previous = Some(task.stream);
            let offset = match pdf.entry(task.stream.0) {
                Some(Entry::Direct { offset, .. }) => Some(offset.0),
                _ => None,
            };
            streams.push(json!({"id":task.stream.0,"offset":offset}));
        }
        if let Operation::Image { reference, .. } = task.operation
            && let Some(mark) = task.state.marked
            && let Some(id) = mark.structure
            && let Some((text, alt)) = labels.get(&id)
            && (text.is_some() || alt.is_some())
        {
            let quad = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|p| task.state.ctm.apply(p));
            figures.push(json!({"image":reference.0,"structure":id.0,"mcid":mark.mcid,
                "quad":quad,"text":text.as_ref().map(|s|&s.text),"alt":alt.as_ref().map(|s|&s.text)}));
        }
    }
    Ok(
        json!({"title":title.map(|s|s.text),"outline":outline,"notes":notes,"figures":figures,
        "version":format!("{major}.{minor}"),"streams":streams}),
    )
}
