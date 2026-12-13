use super::Word;
use hebi::access::{AccessError, AccessError::Corrupt, Region};

const HEADER: &str =
    "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

pub(super) fn parse(bytes: &[u8], crop: Region) -> Result<Vec<Word>, AccessError> {
    let mut rows = str::from_utf8(bytes).map_err(|_| Corrupt)?.lines();
    let page = format!(
        "1\t1\t0\t0\t0\t0\t0\t0\t{}\t{}\t-1\t",
        crop.width, crop.height
    );
    if rows.next() != Some(HEADER) || rows.next() != Some(&page) {
        return Err(Corrupt);
    }
    let mut words = Vec::new();
    let mut previous = [0; 4];
    for row in rows {
        let mut fields = row.splitn(12, '\t');
        let mut number = || {
            fields
                .next()
                .ok_or(Corrupt)?
                .parse::<u32>()
                .map_err(|_| Corrupt)
        };
        let level = number()?;
        if number()? != 1 || !(2..=5).contains(&level) {
            return Err(Corrupt);
        }
        if level != 5 {
            continue;
        }
        let order = [number()?, number()?, number()?, number()?];
        let x = number()? as usize;
        let y = number()? as usize;
        let width = number()? as usize;
        let height = number()? as usize;
        let confidence = fields
            .next()
            .ok_or(Corrupt)?
            .parse::<f32>()
            .map_err(|_| Corrupt)?;
        let text = fields.next().ok_or(Corrupt)?;
        if order.contains(&0)
            || order <= previous
            || text.is_empty()
            || !(0.0..=100.0).contains(&confidence)
            || width == 0
            || height == 0
            || x.checked_add(width).is_none_or(|end| end > crop.width)
            || y.checked_add(height).is_none_or(|end| end > crop.height)
        {
            return Err(Corrupt);
        }
        let region = Region {
            x: crop.x + x,
            y: crop.y + y,
            width,
            height,
            ..crop
        };
        words.push(Word {
            text: text.to_owned(),
            region,
            order,
            confidence,
        });
        previous = order;
    }
    Ok(words)
}
