use super::backup::backup_to;
#[cfg(unix)]
use super::extract::{is_safe_relative_path, selection_key};
use super::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "rwr-rwrmi-workshop-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes an RWRMI package archive the way `bundle_mod` produces one:
/// `config.json` at the archive root plus a `media/` tree.
fn write_archive(path: &Path) {
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("config.json", options).unwrap();
    std::io::Write::write_all(&mut writer, b"{\"name\":\"Alpha\"}").unwrap();
    writer
        .start_file("media/packages/Alpha/package_config.xml", options)
        .unwrap();
    std::io::Write::write_all(&mut writer, b"<package/>").unwrap();
    writer
        .start_file("media/packages/Alpha/a.rwmod", options)
        .unwrap();
    std::io::Write::write_all(&mut writer, b"mod").unwrap();
    writer.finish().unwrap();
}

fn workshop_item(lib: &Path, id: &str) -> PathBuf {
    lib.join("steamapps")
        .join("workshop")
        .join("content")
        .join(crate::steam_library::RWR_APP_ID)
        .join(id)
}

#[test]
fn workshop_scan_lists_only_items_with_an_archive() {
    let root = temp_root("scan");
    let lib = root.join("lib");
    let game = lib.join("steamapps").join("common").join("Game");
    fs::create_dir_all(&game).unwrap();

    // 1001 ships the archive; 1002 only carries an unpacked `media/` tree.
    let zipped = workshop_item(&lib, "1001");
    fs::create_dir_all(&zipped).unwrap();
    write_archive(&zipped.join("Alpha-1.0.0.zip"));
    let unpacked = workshop_item(&lib, "1002");
    let package = unpacked.join("media").join("packages").join("Beta");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("package_config.xml"), b"<package/>").unwrap();

    let views = rwrmi_scan_workshop(game.to_string_lossy().into_owned(), None).unwrap();

    assert_eq!(views.len(), 1, "only the archived item is installable");
    let row = &views[0];
    assert_eq!(row.item_id, "1001");
    assert_eq!(row.kind, "rwrmi");
    assert_eq!(row.package_count, 1);
    assert_eq!(row.title, "Alpha-1.0.0");
    assert_eq!(row.path, zipped.to_string_lossy());
    assert_eq!(Path::new(&row.archive), zipped.join("Alpha-1.0.0.zip"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn duplicate_destination_archive_preserves_existing_backup() {
    let root = temp_root("dup-dest");
    let item = root.join("item").join("1001");
    let target = root.join("game");
    let backup_prefix = root.join("backup_prefix");
    let backup_file = root.join("backup").join("backup.zip");
    fs::create_dir_all(&item).unwrap();
    fs::create_dir_all(target.join("media")).unwrap();
    fs::create_dir_all(backup_file.parent().unwrap()).unwrap();
    fs::write(target.join("media/a.txt"), b"original").unwrap();
    fs::write(&backup_file, b"sentinel-backup").unwrap();

    let zip_path = item.join("dup.zip");
    {
        let file = fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("config.json", options).unwrap();
        std::io::Write::write_all(&mut writer, b"{\"name\":\"Dup\"}").unwrap();
        writer.start_file("media/a.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, b"first").unwrap();
        writer.start_file("media/./a.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, b"second").unwrap();
        writer.finish().unwrap();
    }

    let err = install_workshop_item_at(
        &item,
        target.to_str().unwrap(),
        Some((&backup_prefix, &backup_file)),
    )
    .unwrap_err();
    assert_eq!(err, "rwrmi.duplicate_destination");
    assert_eq!(fs::read(&backup_file).unwrap(), b"sentinel-backup");
    assert_eq!(fs::read(target.join("media/a.txt")).unwrap(), b"original");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_extracts_the_archive() {
    let root = temp_root("install");
    let item = root.join("item").join("1001");
    fs::create_dir_all(&item).unwrap();
    write_archive(&item.join("Alpha-1.0.0.zip"));
    // Files beside the archive must not be copied.
    fs::write(item.join("screenshot.jpg"), b"png").unwrap();
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();

    let media = rwrmi_install_workshop_item(
        item.to_string_lossy().into_owned(),
        target.to_string_lossy().into_owned(),
    )
    .unwrap();

    assert_eq!(media, target.join("media").to_string_lossy());
    // `config.json` is bundle metadata and never lands in the game dir.
    assert!(!target.join("config.json").exists());
    assert!(target
        .join("media")
        .join("packages")
        .join("Alpha")
        .join("a.rwmod")
        .is_file());
    assert!(!target.join("screenshot.jpg").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_skips_archives_entries_that_escape_the_target() {
    let root = temp_root("zip-slip");
    let item = root.join("item");
    fs::create_dir_all(&item).unwrap();
    let archive = item.join("Alpha-1.0.0.zip");
    let file = fs::File::create(&archive).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("config.json", options).unwrap();
    std::io::Write::write_all(&mut writer, b"{\"name\":\"Alpha\"}").unwrap();
    writer.start_file("../escaped.txt", options).unwrap();
    std::io::Write::write_all(&mut writer, b"pwned").unwrap();
    writer
        .start_file("media/packages/Alpha/a.rwmod", options)
        .unwrap();
    std::io::Write::write_all(&mut writer, b"mod").unwrap();
    writer.finish().unwrap();
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();

    let media = rwrmi_install_workshop_item(
        item.to_string_lossy().into_owned(),
        target.to_string_lossy().into_owned(),
    )
    .unwrap();

    assert_eq!(media, target.join("media").to_string_lossy());
    // A `..` entry must not be extracted outside the target directory.
    assert!(!root.join("escaped.txt").exists());
    assert!(target
        .join("media")
        .join("packages")
        .join("Alpha")
        .join("a.rwmod")
        .is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_skips_dotdot_entry_that_resolves_to_an_install_path() {
    let root = temp_root("dotdot-overwrite");
    let item = root.join("item");
    fs::create_dir_all(&item).unwrap();
    let archive = item.join("Alpha-1.0.0.zip");
    let file = fs::File::create(&archive).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("config.json", options).unwrap();
    std::io::Write::write_all(&mut writer, b"{\"name\":\"Alpha\"}").unwrap();
    // `media/new/../packages/Alpha/a.rwmod` normalizes to an installed
    // path; accepting it would overwrite without backing up `a.rwmod`.
    writer
        .start_file("media/new/../packages/Alpha/a.rwmod", options)
        .unwrap();
    std::io::Write::write_all(&mut writer, b"replacement").unwrap();
    writer.finish().unwrap();
    let target = root.join("game");
    let package = target.join("media").join("packages").join("Alpha");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("a.rwmod"), b"old").unwrap();
    let prefix = root.join("cache");
    let backup_file = root.join("backup.zip");

    install_workshop_item_at(
        &item,
        &target.to_string_lossy(),
        Some((prefix.as_path(), backup_file.as_path())),
    )
    .unwrap();

    assert_eq!(
        fs::read(package.join("a.rwmod")).unwrap(),
        b"old",
        "a `..` entry must not overwrite an installed file"
    );
    assert!(
        !backup_file.exists(),
        "nothing was extracted, so no backup is needed"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn extract_zip_selection_uses_the_read_zip_path_key() {
    let root = temp_root("selection");
    let archive = root.join("Alpha-1.0.0.zip");
    let file = fs::File::create(&archive).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    writer
        .start_file("media/packages/Alpha/a.rwmod", options)
        .unwrap();
    std::io::Write::write_all(&mut writer, b"a").unwrap();
    writer
        .start_file("media/packages/Alpha/b.rwmod", options)
        .unwrap();
    std::io::Write::write_all(&mut writer, b"b").unwrap();
    writer.finish().unwrap();
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();

    extract_zip(
        &archive.to_string_lossy(),
        &target.to_string_lossy(),
        Some(vec!["media/packages/Alpha/a.rwmod".to_string()]),
    )
    .unwrap();

    assert!(target
        .join("media")
        .join("packages")
        .join("Alpha")
        .join("a.rwmod")
        .is_file());
    assert!(!target
        .join("media")
        .join("packages")
        .join("Alpha")
        .join("b.rwmod")
        .exists());

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn selection_key_preserves_a_literal_backslash_filename() {
    // On Unix `\tmp\victim` is one relative filename, not `/tmp/victim`.
    let path = Path::new("\\tmp\\victim");
    let key = selection_key(path);
    assert_eq!(key, "\\tmp\\victim");
    assert!(is_safe_relative_path(Path::new(&key)));
}

#[test]
fn backup_to_rejects_absolute_paths() {
    let root = temp_root("backup-abs");
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();
    let external = root.join("victim.txt");
    fs::write(&external, b"outside").unwrap();
    let prefix = root.join("cache");
    let backup_file = root.join("backup.zip");

    backup_to(
        &prefix,
        &backup_file,
        vec![external.to_string_lossy().into_owned()],
        &target.to_string_lossy(),
    )
    .unwrap();

    assert_eq!(fs::read(&external).unwrap(), b"outside");
    let file = fs::File::open(&backup_file).unwrap();
    let archive = zip::ZipArchive::new(file).unwrap();
    assert_eq!(archive.len(), 0, "no entry may escape the backup prefix");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_rejects_item_without_archive() {
    let root = temp_root("no-archive");
    let item = root.join("item");
    let package = item.join("media").join("packages").join("Alpha");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("package_config.xml"), b"<package/>").unwrap();
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();

    let result = rwrmi_install_workshop_item(
        item.to_string_lossy().into_owned(),
        target.to_string_lossy().into_owned(),
    );
    assert_eq!(result, Err("rwrmi.no_archive".to_string()));
    assert!(!target.join("media").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_rejects_a_zip_without_config() {
    let root = temp_root("bad-zip");
    let item = root.join("item");
    fs::create_dir_all(&item).unwrap();
    // A plain zip (fonts, item bundle) is not an RWRMI package.
    let file = fs::File::create(item.join("fonts.zip")).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    writer
        .start_file(
            "media/fonts/x.ttf",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    std::io::Write::write_all(&mut writer, b"ttf").unwrap();
    writer.finish().unwrap();
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();

    let result = rwrmi_install_workshop_item(
        item.to_string_lossy().into_owned(),
        target.to_string_lossy().into_owned(),
    );
    assert_eq!(result, Err("rwrmi.no_archive".to_string()));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_rejects_missing_target() {
    let root = temp_root("no-target");
    let item = root.join("item");
    fs::create_dir_all(&item).unwrap();
    write_archive(&item.join("Alpha-1.0.0.zip"));

    let result = rwrmi_install_workshop_item(
        item.to_string_lossy().into_owned(),
        root.join("missing").to_string_lossy().into_owned(),
    );
    assert_eq!(result, Err("rwrmi.target_missing".to_string()));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_backs_up_overwritten_files() {
    let root = temp_root("backup");
    let item = root.join("item");
    fs::create_dir_all(&item).unwrap();
    write_archive(&item.join("Alpha-1.0.0.zip"));
    let target = root.join("game");
    let package = target.join("media").join("packages").join("Alpha");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("a.rwmod"), b"old").unwrap();
    let prefix = root.join("cache");
    let backup_file = root.join("backup.zip");

    install_workshop_item_at(
        &item,
        &target.to_string_lossy(),
        Some((prefix.as_path(), backup_file.as_path())),
    )
    .unwrap();

    // The install replaced the file...
    assert_eq!(
        fs::read(package.join("a.rwmod")).unwrap(),
        b"mod",
        "archive content wins"
    );
    // ...and the previous bytes are recoverable from the backup zip.
    let file = fs::File::open(&backup_file).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut recovered = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().replace('\\', "/");
        let name = name.trim_start_matches('/');
        if name == "media/packages/Alpha/a.rwmod" {
            std::io::Read::read_to_end(&mut entry, &mut recovered).unwrap();
        }
    }
    assert_eq!(recovered, b"old", "backup holds the overwritten bytes");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_install_without_existing_files_makes_no_backup() {
    let root = temp_root("fresh");
    let item = root.join("item");
    fs::create_dir_all(&item).unwrap();
    write_archive(&item.join("Alpha-1.0.0.zip"));
    let target = root.join("game");
    fs::create_dir_all(&target).unwrap();
    let prefix = root.join("cache");
    let backup_file = root.join("backup.zip");

    install_workshop_item_at(
        &item,
        &target.to_string_lossy(),
        Some((prefix.as_path(), backup_file.as_path())),
    )
    .unwrap();

    assert!(!backup_file.exists(), "nothing was overwritten");
    assert!(target
        .join("media")
        .join("packages")
        .join("Alpha")
        .join("a.rwmod")
        .is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn workshop_scan_rejects_layout_without_steam() {
    let root = temp_root("no-steam");
    let game = root.join("PlainGame");
    fs::create_dir_all(&game).unwrap();

    let result = rwrmi_scan_workshop(game.to_string_lossy().into_owned(), None);
    assert_eq!(result, Err("rwrmi.no_workshop".to_string()));

    let _ = fs::remove_dir_all(&root);
}
