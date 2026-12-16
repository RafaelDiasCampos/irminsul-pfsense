use std::fs::{self, File};
use std::path::Path;
use std::{
    env,
    io::{self, Read},
};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use winresource::WindowsResource;

#[tokio::main]
async fn main() -> io::Result<()> {
    // Download new game data and save it in a location to be included by the source.
    let out_dir = env::var_os("OUT_DIR").unwrap();
    let cache_path = Path::new(&out_dir).join("game_data.json");
    let out_path = Path::new(&out_dir).join("game_data.gz");
    let json_out_path = Path::new(&out_dir).join("game_data.json");
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR").unwrap();
    let manifest_dir = Path::new(&manifest_dir);
    let bundled_gzip_path = manifest_dir.join("data/game_data.gz");
    let bundled_json_path = manifest_dir.join("data/game_data.json");
    println!("cargo:rerun-if-env-changed=IRMS_DATA_OFFLINE");
    println!("cargo:rerun-if-changed=data/game_data.gz");
    println!("cargo:rerun-if-changed=data/game_data.json");

    if env::var_os("CARGO_FEATURE_PFSENSE").is_some() {
        // Use the raw snapshot so FreeBSD builds and the pfSense runtime do
        // not depend on gzip decoding.
        println!("cargo:warning=Using checked-in raw game data snapshot");
        fs::copy(&bundled_json_path, &json_out_path)?;
        validate_game_data_json(&json_out_path)?;
    } else {
        // Keep offline builds independent of network access.
        if env::var_os("IRMS_DATA_OFFLINE").is_some() {
            fs::copy(&bundled_gzip_path, &out_path)?;
        } else {
            let mut db = anime_game_data::AnimeGameData::new_with_cache(&cache_path);
            let should_update = db.needs_update().await.unwrap_or(true);
            if should_update && let Err(error) = db.update().await {
                println!("cargo:warning=Game data update failed: {error}");
            }

            let save_result = File::create(&out_path).and_then(|file| {
                let mut encoder = GzEncoder::new(file, Compression::best());
                db.save_to_writer(&mut encoder).map_err(io::Error::other)?;
                encoder.finish().map(|_| ())
            });
            if save_result.is_err() {
                fs::copy(&bundled_gzip_path, &out_path)?;
            }
        }

        // Check the exact embedded snapshot with the same parser used by the
        // runtime before producing an executable.
        validate_game_data_gzip(&out_path)?;
    }

    // Add icon to windows binary.
    if env::var_os("CARGO_CFG_WINDOWS").is_some() {
        WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()?;
    }

    #[cfg(all(unix, feature = "static-libpcap"))]
    {
        println!("cargo:rustc-link-lib=static=pcap");
    }
    Ok(())
}

fn validate_game_data_gzip(path: &Path) -> io::Result<()> {
    let mut json = Vec::new();
    GzDecoder::new(File::open(path)?).read_to_end(&mut json)?;
    validate_game_data_json_bytes(&json)
}

fn validate_game_data_json(path: &Path) -> io::Result<()> {
    validate_game_data_json_bytes(&fs::read(path)?)
}

fn validate_game_data_json_bytes(json: &[u8]) -> io::Result<()> {
    anime_game_data::AnimeGameData::new_from_reader(io::Cursor::new(json))
        .map(|_| ())
        .map_err(io::Error::other)
}
