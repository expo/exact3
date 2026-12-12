//! Read named, trimmed rectangles in Aseprite export order. Duplicate pixels retain distinct frames.
use crate::gltf_json::{self, Json};
use crate::{Fault, Seeds};
use std::collections::{BTreeMap, BTreeSet};

mod timing;
pub(super) use timing::clips;
use timing::{Direction, Tag};

pub(super) fn fault(why: String) -> Fault {
    Fault::new(
        "A-aseprite",
        why,
        "check the named frame, slice or tag in the Aseprite JSON array export",
    )
}

type Rect = [u32; 4];
type Point = [i32; 2];

#[derive(Clone, PartialEq)]
struct Frame {
    name: String,
    duration: u32,
    cell: u32,
    size: [u32; 2],
    pivot: Point,
}

pub(super) struct Sheet {
    frames: Vec<Frame>,
    pub(super) rects: Vec<(String, Rect, Point)>,
    tags: Vec<Tag>,
    hitbox: Option<Vec<[i32; 4]>>,
    lift: Option<Vec<i32>>,
}

impl Sheet {
    pub(super) fn bind_cells(&mut self, bytes: &[u8]) -> Result<(), String> {
        let picture =
            exact_game_asset::record::picture(bytes).map_err(|_| "invalid baked picture")?;
        let cells: BTreeMap<_, _> = (0..picture.frames())
            .filter_map(|i| picture.rect(i).map(|rect| (rect.name, i)))
            .collect();
        for (index, frame) in self.frames.iter_mut().enumerate() {
            let key = exact_game_core::data::fnv1a(frame.name.as_bytes());
            frame.cell = *cells.get(&key).ok_or_else(|| {
                format!("frame {index} ({}): missing baked rectangle", frame.name)
            })?;
        }
        Ok(())
    }
}

fn unsigned(row: &Json, key: &str) -> Result<u32, String> {
    row.get(key)
        .index()
        .map(|n| n as u32)
        .map_err(|e| format!("{key}: {e}"))
}

fn size(row: &Json) -> Result<[u32; 2], String> {
    Ok([unsigned(row, "w")?, unsigned(row, "h")?])
}

fn rect(row: &Json, limits: [u32; 2]) -> Result<Rect, String> {
    let [w, h] = size(row)?;
    let (x, y) = (unsigned(row, "x")?, unsigned(row, "y")?);
    if w == 0
        || h == 0
        || x.checked_add(w).is_none_or(|n| n > limits[0])
        || y.checked_add(h).is_none_or(|n| n > limits[1])
    {
        return Err(format!(
            "rectangle ({x}, {y}, {w}, {h}) outside {} by {}",
            limits[0], limits[1]
        ));
    }
    Ok([x, y, w, h])
}

fn point(value: &Json) -> Result<Point, String> {
    fn coord(v: &Json) -> Result<i32, String> {
        match v {
            Json::Number(n)
                if n.fract() == 0. && *n >= i32::MIN as f64 && *n <= i32::MAX as f64 =>
            {
                Ok(*n as i32)
            }
            _ => Err("expected a signed pixel coordinate".into()),
        }
    }
    Ok([coord(value.get("x"))?, coord(value.get("y"))?])
}

type Slices<'a> = BTreeMap<&'a str, BTreeMap<usize, &'a Json>>;

fn slice_keys(meta: &Json, count: usize) -> Result<Slices<'_>, String> {
    let mut slices = BTreeMap::new();
    for row in meta.get("slices").optional_list()? {
        let name = row.get("name").text()?;
        if !matches!(name, "pivot" | "hitbox" | "lift") {
            continue;
        }
        let mut keys = BTreeMap::new();
        for key in row.get("keys").list()? {
            let frame = key.get("frame").index()?;
            if frame >= count || keys.insert(frame, key).is_some() {
                return Err(format!("slice {name}: invalid or duplicate frame {frame}"));
            }
        }
        if slices.insert(name, keys).is_some() {
            return Err(format!("duplicate slice {name}"));
        }
    }
    Ok(slices)
}

fn pixel(n: i64) -> Result<i32, String> {
    i32::try_from(n).map_err(|_| "pixel coordinate exceeds i32".into())
}

fn read_frame(
    sheet: &mut Sheet,
    row: &Json,
    image: [u32; 2],
    slices: &Slices<'_>,
    name: &str,
) -> Result<(), String> {
    let index = sheet.frames.len();
    let rotated = row.get("rotated");
    if !rotated.absent() && rotated.flag()? {
        return Err("export the sheet without rotated cels".into());
    }
    let duration = unsigned(row, "duration")?;
    if duration == 0 {
        return Err("zero duration".into());
    }
    let original = size(row.get("sourceSize"))?;
    let trim = rect(row.get("spriteSourceSize"), original)?;
    let atlas = rect(row.get("frame"), image)?;
    if trim[2..] != atlas[2..] {
        return Err("trimmed width or height differs from its atlas rectangle".into());
    }
    let key = |name: &str| {
        slices
            .get(name)?
            .range(..=index)
            .next_back()
            .map(|(_, row)| *row)
    };
    let pivot = if let Some(k) = key("pivot") {
        let [x, y] = point(k.get("bounds"))?;
        let [dx, dy] = point(k.get("pivot"))?;
        [
            pixel(i64::from(x) + i64::from(dx))?,
            pixel(i64::from(y) + i64::from(dy))?,
        ]
    } else {
        [
            pixel(i64::from(original[0] / 2))?,
            pixel(i64::from(original[1]))?,
        ]
    };
    let relative = [
        pixel(i64::from(pivot[0]) - i64::from(trim[0]))?,
        pixel(i64::from(pivot[1]) - i64::from(trim[1]))?,
    ];
    if let Some(hits) = &mut sheet.hitbox {
        let hit = if let Some(k) = key("hitbox") {
            let bounds = k.get("bounds");
            let [x, y] = point(bounds)?;
            let [w, h] = size(bounds)?;
            [
                pixel(i64::from(x) - i64::from(pivot[0]))?,
                pixel(i64::from(y) - i64::from(pivot[1]))?,
                pixel(i64::from(w))?,
                pixel(i64::from(h))?,
            ]
        } else {
            [0; 4]
        };
        hits.push(hit);
    }
    if let Some(lifts) = &mut sheet.lift {
        let lift = if let Some(k) = key("lift") {
            pixel(i64::from(pivot[1]) - i64::from(point(k.get("bounds"))?[1]))?
        } else {
            0
        };
        lifts.push(lift);
    }
    sheet.frames.push(Frame {
        name: name.into(),
        duration,
        cell: 0,
        size: original,
        pivot,
    });
    sheet.rects.push((name.into(), atlas, relative));
    Ok(())
}

pub(super) fn read(json: &[u8], png: &[u8], seeds: Seeds) -> Result<Sheet, String> {
    let root = gltf_json::parse(json)?;
    let array = root.get("frames").list()?;
    if array.is_empty() || array.len() > 1 << 24 {
        return Err("invalid frame count".into());
    }
    let meta = root.get("meta");
    let image = crate::png::size(png, seeds)?;
    if size(meta.get("size"))? != image {
        return Err("exported sheet size differs from the PNG".into());
    }
    let slices = slice_keys(meta, array.len())?;
    let mut sheet = Sheet {
        frames: Vec::new(),
        rects: Vec::new(),
        tags: Vec::new(),
        hitbox: slices.contains_key("hitbox").then(Vec::new),
        lift: slices.contains_key("lift").then(Vec::new),
    };
    let mut names = BTreeSet::new();
    for (index, row) in array.iter().enumerate() {
        let name = row
            .get("filename")
            .text()
            .map_err(|e| format!("frame {index} filename: {e}"))?;
        if name.is_empty() || !names.insert(name) {
            return Err(format!(
                "frame {index}: empty or duplicate filename {name:?}"
            ));
        }
        read_frame(&mut sheet, row, image, &slices, name)
            .map_err(|e| format!("frame {index} ({name}): {e}"))?;
    }
    let mut tags = BTreeSet::new();
    for raw in meta.get("frameTags").optional_list()? {
        let name = raw.get("name").text()?;
        let boundary = |key: &str| {
            raw.get(key)
                .index()
                .map_err(|e| format!("tag {name:?} {key}: {e}"))
        };
        let (from, to) = (boundary("from")?, boundary("to")?);
        if name.is_empty()
            || name.contains('/')
            || !tags.insert(name)
            || from > to
            || to >= array.len()
        {
            return Err(format!(
                "tag {name:?}: invalid name or frame range {from}..{to}"
            ));
        }
        let direction = Direction::parse(
            raw.get("direction")
                .text()
                .map_err(|e| format!("tag {name:?} direction: {e}"))?,
        )
        .ok_or_else(|| format!("tag {name}: invalid direction"))?;
        sheet.tags.push(Tag {
            name: name.into(),
            from,
            to,
            direction,
        });
    }
    sheet.tags.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(sheet)
}
