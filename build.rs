use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use anime_game_data::{AnimeGameData, SkillType};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use winresource::WindowsResource;

#[tokio::main]
async fn main() -> io::Result<()> {
    // Always download fresh metadata, even when Cargo would otherwise reuse a
    // previous build. The intentionally absent file makes Cargo rerun this
    // script on the next build.
    let out_dir = env::var_os("OUT_DIR").unwrap();
    let out_dir = Path::new(&out_dir);
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-changed={}",
        out_dir.join("refresh-game-data-on-every-build").display()
    );

    println!("cargo:warning=Downloading fresh game data from upstream");
    let mut db = AnimeGameData::new();
    db.update().await.map_err(|error| {
        io::Error::other(format!("Unable to download fresh game data: {error:#}"))
    })?;

    let mut json = Vec::new();
    db.save_to_writer(&mut json).map_err(io::Error::other)?;
    validate_game_data_json_bytes(&json)?;
    fs::write(out_dir.join("game_data.json"), &json)?;

    // pfSense embeds raw JSON, while desktop builds embed gzip. Generate the
    // latter only when needed to avoid introducing gzip into the pfSense build.
    if env::var_os("CARGO_FEATURE_PFSENSE").is_none()
        || env::var_os("CARGO_FEATURE_DESKTOP").is_some()
    {
        let out_path = out_dir.join("game_data.gz");
        let mut encoder = GzEncoder::new(File::create(&out_path)?, Compression::best());
        encoder.write_all(&json)?;
        encoder.finish()?;
        validate_game_data_gzip(&out_path)?;
    }
    println!("cargo:warning=Fresh game data validated successfully");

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

fn validate_game_data_json_bytes(json: &[u8]) -> io::Result<()> {
    let db = AnimeGameData::new_from_reader(json).map_err(io::Error::other)?;

    // Reject incomplete or outdated upstream data before shipping a package.
    // These two playable 7.3 avatars and skill IDs were confirmed in captures.
    for (avatar_id, name, skills) in [
        (10000149, "Anastasya", [11491, 11492, 11495]),
        (10000147, "Danica", [11471, 11472, 11475]),
    ] {
        let actual = db.get_character(avatar_id).map_err(io::Error::other)?;
        if actual != name {
            return Err(io::Error::other(format!(
                "Unexpected name for avatar {avatar_id}: {actual}"
            )));
        }
        for (id, expected) in
            skills
                .into_iter()
                .zip([SkillType::Auto, SkillType::Skill, SkillType::Burst])
        {
            if *db.get_skill_type(id).map_err(io::Error::other)? != expected {
                return Err(io::Error::other(format!(
                    "Unexpected skill type for {name}, skill {id}"
                )));
            }
        }
    }
    Ok(())
}
