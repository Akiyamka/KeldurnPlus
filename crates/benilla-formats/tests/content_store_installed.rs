//! Explicit decode smoke over the caller's installed Keldurn resources; no assets are embedded.

use std::io::{Cursor, Read, Seek, SeekFrom};

use benilla_adt::{parse_adt, ParsedAdt};
use benilla_formats::{
    load_area_table_catalog, load_map_catalog, load_sound_kit_catalog, load_spell_catalog,
    read_texture_rgba, Chain, CharCreateCatalog, CharSections,
};
use benilla_m2::parse_m2;
use benilla_wdt::{WdtReader, WowVersion};
use benilla_wmo::{parse_wmo, ParsedWmo};

#[test]
#[ignore = "requires installed Keldurn resources in WOW_DATA"]
fn installed_resources_decode_through_the_content_store() {
    let data = benilla_formats::wow_data_or_skip!();
    let mut chain = Chain::open(&data).expect("opening installed Keldurn resources");
    assert!(
        chain.manifest_path().is_some(),
        "this smoke requires the Keldurn backend"
    );
    println!("manifest: {}", chain.manifest_path().unwrap().display());

    let areas = load_area_table_catalog(&mut chain).expect("AreaTable.dbc schema/records");
    let maps = load_map_catalog(&mut chain).expect("Map.dbc schema/records");
    let spells = load_spell_catalog(&mut chain).expect("Spell.dbc and related schema/records");
    let sounds = load_sound_kit_catalog(&mut chain).expect("SoundEntries.dbc schema/records");
    let _characters = CharCreateCatalog::load(&mut chain).expect("character creation DBCs");
    let _sections = CharSections::load(&mut chain).expect("character texture sections");
    assert!(!areas.is_empty());
    assert!(!spells.is_empty());
    assert!(!sounds.is_empty());
    assert!(maps.directory(0).is_some());
    println!(
        "DBC: areas={}, spells={}, sound kits={}",
        areas.len(),
        spells.len(),
        sounds.len()
    );

    let icon = "Interface\\Icons\\INV_Sword_04.blp";
    let (width, height, rgba) = read_texture_rgba(&mut chain, icon).expect("BLP pixel decode");
    assert!(width > 0 && height > 0);
    assert_eq!(rgba.len(), width as usize * height as usize * 4);
    println!(
        "BLP: {icon}: {width}x{height}, {} decoded bytes",
        rgba.len()
    );

    for (name, version) in [
        ("Character\\Human\\Male\\HumanMale.m2", 256u32),
        ("Creature\\Cupid\\Cupid.m2", 257u32),
    ] {
        let bytes = chain.read(name).unwrap();
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), version);
        let parsed =
            parse_m2(&mut Cursor::new(bytes.as_slice())).expect("M2 geometry/animation decode");
        assert!(!parsed.model().vertices.is_empty());
        assert!(!parsed.model().bones.is_empty());
        println!(
            "M2 v{version}: {name}: {} vertices, {} bones",
            parsed.model().vertices.len(),
            parsed.model().bones.len()
        );
    }

    let root = "World\\WMO\\Azeroth\\Buildings\\Duskwood_Human_Farm\\Duskwood_Human_Farm.wmo";
    let group = "World\\WMO\\Azeroth\\Buildings\\Duskwood_Human_Farm\\Duskwood_Human_Farm_000.wmo";
    let bytes = chain.read(root).unwrap();
    let ParsedWmo::Root(parsed) =
        parse_wmo(&mut Cursor::new(bytes.as_slice())).expect("WMO root decode")
    else {
        panic!("expected WMO root");
    };
    assert!(parsed.n_groups > 0);
    assert!(!parsed.materials.is_empty());
    println!(
        "WMO root: {root}: {} groups, {} materials",
        parsed.n_groups,
        parsed.materials.len()
    );
    let bytes = chain.read(group).unwrap();
    let ParsedWmo::Group(parsed) =
        parse_wmo(&mut Cursor::new(bytes.as_slice())).expect("WMO group geometry decode")
    else {
        panic!("expected WMO group");
    };
    assert!(!parsed.vertex_positions.is_empty());
    assert!(!parsed.vertex_indices.is_empty());
    println!(
        "WMO group: {group}: {} vertices, {} indices",
        parsed.vertex_positions.len(),
        parsed.vertex_indices.len()
    );

    let name = "World\\Maps\\Azeroth\\Azeroth_32_48.adt";
    let bytes = chain.read(name).unwrap();
    let ParsedAdt::Root(parsed) =
        parse_adt(&mut Cursor::new(bytes.as_slice())).expect("ADT terrain decode");
    assert!(!parsed.mcnk_chunks.is_empty());
    assert!(!parsed.textures.is_empty());
    println!(
        "ADT: {name}: {} chunks, {} textures",
        parsed.mcnk_chunks.len(),
        parsed.textures.len()
    );

    let name = "World\\Maps\\Azeroth\\Azeroth.wdt";
    let source = chain.file_for(name).unwrap();
    let mut stream = source.open().expect("opening seekable WDT source");
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix).unwrap();
    stream.seek(SeekFrom::Start(0)).unwrap();
    let wdt = WdtReader::new(stream, WowVersion::Classic)
        .read()
        .expect("WDT streaming parse");
    assert!(wdt.get_tile(32, 48).unwrap().has_adt);
    println!("WDT: {name}: selected ADT tile present");
}
