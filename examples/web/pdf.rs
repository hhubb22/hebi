use super::{Result, error};
use hebi::{
    pdf::{
        Bootstrap, Entry, ObjectRef, Page,
        graphics::{Operation, PreparedPage, Viewport},
        text::{Outline, StructureKid},
    },
    raster::{Format, Layout, Surface},
    source::Cancellation,
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn paint(
    prepared: &PreparedPage,
    viewport: &Viewport,
    width: u32,
    height: u32,
    rows: u32,
    cancel: &Cancellation,
) -> Result<Vec<u8>> {
    let stride = width as usize * 4;
    let mut pixels = Vec::with_capacity(stride * height as usize);
    for y in (0..height).step_by(rows as usize) {
        let tile = Layout {
            width,
            height: (height - y).min(rows),
            stride,
            format: Format::Rgba8,
        };
        let bytes = vec![255; tile.byte_len().map_err(error)?];
        let mut surface = Surface::new(tile, bytes.into())
            .map_err(error)?
            .with_origin([0, y]);
        prepared
            .render(&mut surface, viewport, cancel)
            .map_err(error)?;
        pixels.extend_from_slice(surface.bytes());
    }
    Ok(pixels)
}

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

pub(super) fn details(
    pdf: &Bootstrap<'_>,
    page: &Page,
    prepared: &PreparedPage,
    cancel: &Cancellation,
) -> Result<Value> {
    let (major, minor) = pdf.page_tree(cancel).map_err(error)?.effective_version();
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
        && let Some(tree) = pdf.structure_tree(cancel).map_err(error)?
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
