//! `WorldMapOverlay.dbc`: the textures drawn over a `WorldMapArea`'s map when one of up to four
//! `AreaTable` sub-regions is discovered or hovered, with their placement and hit rect. vmangos
//! keeps only the id and area columns (`WorldMapOverlayEntry`, `DBCStructure.h:752`).

use std::collections::HashMap;

use anyhow::{Context, Result};
use benilla_dbc::{FieldType, Schema, SchemaField};

use crate::Chain;
use crate::dbc::{parse, str_at, u32_at};

const WORLD_MAP_OVERLAY: &str = "DBFilesClient\\WorldMapOverlay.dbc";

/// One overlay: a sub-region's texture and placement.
#[derive(Clone, Debug)]
pub struct WorldMapOverlay {
    /// The `WorldMapArea.dbc` id this overlay draws over.
    pub world_map_area_id: u32,
    /// The `AreaTable.dbc` ids the highlight covers; 0 is an empty slot.
    pub area_id: [u32; 4],
    /// 0 on every shipped row.
    pub map_point_x: u32,
    pub map_point_y: u32,
    /// A basename under `Interface\WorldMap\<WorldMapArea name>\`.
    pub texture_name: String,
    pub texture_width: u32,
    pub texture_height: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub hit_rect_top: u32,
    pub hit_rect_left: u32,
    pub hit_rect_bottom: u32,
    pub hit_rect_right: u32,
}

/// `WorldMapOverlay.dbc` rows grouped by `WorldMapAreaID`.
pub struct WorldMapOverlayCatalog {
    by_area: HashMap<u32, Vec<WorldMapOverlay>>,
}

impl WorldMapOverlayCatalog {
    pub fn for_area(&self, world_map_area_id: u32) -> &[WorldMapOverlay] {
        self.by_area
            .get(&world_map_area_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn len(&self) -> usize {
        self.by_area.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.by_area.is_empty()
    }
}

fn schema() -> Schema {
    let mut s = Schema::new("WorldMapOverlay");
    for name in ["ID", "WorldMapAreaID"] {
        s.add_field(SchemaField::new(name, FieldType::UInt32));
    }
    s.add_field(SchemaField::new_array("AreaID", FieldType::UInt32, 4));
    for name in ["MapPointX", "MapPointY"] {
        s.add_field(SchemaField::new(name, FieldType::UInt32));
    }
    s.add_field(SchemaField::new("TextureName", FieldType::String));
    for name in [
        "TextureWidth",
        "TextureHeight",
        "OffsetX",
        "OffsetY",
        "HitRectTop",
        "HitRectLeft",
        "HitRectBottom",
        "HitRectRight",
    ] {
        s.add_field(SchemaField::new(name, FieldType::UInt32));
    }
    s
}

/// Read `WorldMapOverlay.dbc` off the patch chain into a [`WorldMapOverlayCatalog`].
pub fn load_world_map_overlay_catalog(chain: &mut Chain) -> Result<WorldMapOverlayCatalog> {
    let bytes = chain
        .read_file(WORLD_MAP_OVERLAY)
        .context("reading WorldMapOverlay.dbc")?;
    parse_world_map_overlays(&bytes)
}

fn parse_world_map_overlays(bytes: &[u8]) -> Result<WorldMapOverlayCatalog> {
    let rs = parse(bytes, schema(), "WorldMapOverlay")?;
    let mut by_area: HashMap<u32, Vec<WorldMapOverlay>> = HashMap::new();
    for r in rs.records() {
        let Some(world_map_area_id) = u32_at(r, 1) else {
            continue;
        };
        let area_id = [
            u32_at(r, 2).unwrap_or(0),
            u32_at(r, 3).unwrap_or(0),
            u32_at(r, 4).unwrap_or(0),
            u32_at(r, 5).unwrap_or(0),
        ];
        let texture_name = str_at(&rs, r, 8).unwrap_or_default();
        let mut texture_width = u32_at(r, 9).unwrap_or(0);
        let texture_height = u32_at(r, 10).unwrap_or(0);
        // These Turtle rows omit a transparent right column from the numbered BLP grid.
        // One pixel of width makes FrameXML count that column and start the next row at the right file.
        if matches!(
            (
                world_map_area_id,
                &area_id,
                texture_name.as_str(),
                texture_width,
                texture_height
            ),
            (81, [1076, 0, 0, 0], "WEBWINDERPATH", 256, 324)
                | (511, [5052, 0, 0, 0], "KANEQNUUN", 512, 430)
        ) {
            texture_width += 1;
        }
        let overlay = WorldMapOverlay {
            world_map_area_id,
            area_id,
            map_point_x: u32_at(r, 6).unwrap_or(0),
            map_point_y: u32_at(r, 7).unwrap_or(0),
            texture_name,
            texture_width,
            texture_height,
            offset_x: u32_at(r, 11).unwrap_or(0),
            offset_y: u32_at(r, 12).unwrap_or(0),
            hit_rect_top: u32_at(r, 13).unwrap_or(0),
            hit_rect_left: u32_at(r, 14).unwrap_or(0),
            hit_rect_bottom: u32_at(r, 15).unwrap_or(0),
            hit_rect_right: u32_at(r, 16).unwrap_or(0),
        };
        let overlays = by_area.entry(world_map_area_id).or_default();
        // Turtle patch-Z appends legacy placements after the rows that match its map textures.
        if !overlay.texture_name.is_empty()
            && overlays.iter().any(|existing| {
                existing.area_id == overlay.area_id
                    && existing
                        .texture_name
                        .eq_ignore_ascii_case(&overlay.texture_name)
            })
        {
            continue;
        }
        overlays.push(overlay);
    }
    Ok(WorldMapOverlayCatalog { by_area })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_from_rows(rows: &[[u32; 17]], strings: &[u8]) -> WorldMapOverlayCatalog {
        let mut bytes = b"WDBC".to_vec();
        for value in [rows.len() as u32, 17, 68, strings.len() as u32]
            .into_iter()
            .chain(rows.iter().flatten().copied())
        {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(strings);
        parse_world_map_overlays(&bytes).unwrap()
    }

    #[test]
    fn duplicate_texture_placement_keeps_the_first_row_for_the_same_areas() {
        let row = |id, zone, area, name, x| {
            [
                id, zone, area, 0, 0, 0, 0, 0, name, 252, 252, x, 5, 0, 0, 0, 0,
            ]
        };
        let strings = b"\0SUNROCKRETREAT\0sunrockretreat\0WEBWINDERPATH\0";
        let rows: [[u32; 17]; 5] = [
            row(1, 81, 460, 1, 260),
            row(2, 81, 1076, 31, 512),
            row(3, 81, 460, 16, 389),
            row(4, 81, 461, 1, 555),
            row(5, 82, 460, 1, 672),
        ];
        let catalog = catalog_from_rows(&rows, strings);
        let offsets: Vec<_> = catalog.for_area(81).iter().map(|o| o.offset_x).collect();
        assert_eq!(offsets, [260, 512, 555]);
        assert_eq!(catalog.for_area(82)[0].offset_x, 672);
    }

    #[test]
    fn turtle_overlays_keep_the_transparent_column_in_the_tile_grid() {
        let strings = b"\0WEBWINDERPATH\0KANEQNUUN\0";
        let rows = [
            [
                438, 81, 1076, 0, 0, 0, 0, 0, 1, 256, 324, 512, 256, 0, 0, 0, 0,
            ],
            [
                626, 511, 5052, 0, 0, 0, 0, 0, 15, 512, 430, 237, 129, 0, 0, 0, 0,
            ],
            [
                928, 82, 1076, 0, 0, 0, 0, 0, 1, 256, 324, 512, 256, 0, 0, 0, 0,
            ],
        ];
        let catalog = catalog_from_rows(&rows, strings);
        assert_eq!(catalog.for_area(81)[0].texture_width, 257);
        assert_eq!(catalog.for_area(511)[0].texture_width, 513);
        assert_eq!(catalog.for_area(82)[0].texture_width, 256);
    }

    #[test]
    fn real_world_map_overlay_has_nonempty_textures_for_teldrassil() {
        let data = crate::wow_data_or_skip!();
        let mut chain = crate::open_chain(&data).expect("open chain");
        let cat = load_world_map_overlay_catalog(&mut chain).expect("load WorldMapOverlay");
        assert_eq!(cat.len(), 526, "all 526 rows load");

        let teldrassil = cat.for_area(41);
        assert!(
            !teldrassil.is_empty(),
            "Teldrassil (WorldMapArea 41) has overlay rows"
        );
        assert!(
            teldrassil.iter().all(|o| !o.texture_name.is_empty()),
            "every overlay row names a texture"
        );
        assert!(
            teldrassil.iter().any(|o| o.texture_name == "DARNASSUS"),
            "the Darnassus sub-zone highlight is present"
        );
    }
}
