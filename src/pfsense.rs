use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use auto_artifactarium::r#gen::protos::{PacketHead, Unk};
use auto_artifactarium::{
    ConnectionPacket, GameCommand, GamePacket, GameSniffer, matches_avatar_packet,
    matches_item_packet,
};
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use clap::Parser;
use protobuf::{Message, UnknownValueRef};
use tokio::time::sleep;
use tracing_subscriber::EnvFilter;

use crate::capture::{BackendType, create_capture};
use crate::player_data::{AvatarInfo, ExportSettings, Item, PlayerData};

mod capture;
mod good;
mod player_data;

const DEFAULT_EXPORT_DIR: &str = "/var/db/irminsul/exports";
const CAPTURE_RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, Parser)]
#[command(version, about = "Headless packet capture service for pfSense")]
struct Args {
    /// Directory where the latest GOOD JSON export for each Genshin UID is stored.
    #[arg(long, default_value = DEFAULT_EXPORT_DIR)]
    export_dir: PathBuf,
}

struct AccountData {
    player_data: PlayerData,
    has_characters: bool,
    has_items: bool,
    name: Option<String>,
}

#[derive(Default)]
struct PendingInventory {
    avatars: Option<Vec<AvatarInfo>>,
    items: Option<Vec<Item>>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let appender = tracing_appender::rolling::never("/var/log", "irminsul.log");
    tracing_subscriber::fmt()
        .compact()
        .with_env_filter(EnvFilter::new("off,irminsul_pfsense::events=info"))
        .with_writer(appender)
        .with_ansi(false)
        .with_target(false)
        .init();

    let args = Args::parse();
    prepare_export_dir(&args.export_dir)?;
    let game_data = Arc::new(load_game_data()?);
    let mut sniffer = GameSniffer::new().set_initial_keys(load_keys()?);
    let mut accounts = HashMap::<u32, AccountData>::new();
    let mut active_uid = None;
    let mut pending_inventory = PendingInventory::default();

    tracing::info!(export_dir = %args.export_dir.display(), "Starting pfSense capture service");
    loop {
        let mut capture = match create_capture(BackendType::Pcap) {
            Ok(capture) => capture,
            Err(error) => {
                tracing::error!(%error, "Unable to start packet capture; retrying");
                sleep(CAPTURE_RETRY_DELAY).await;
                continue;
            }
        };

        tracing::info!("Packet capture started");
        loop {
            match capture.next_packet().await {
                Ok(packet) => {
                    if let Err(error) = handle_packet(
                        packet,
                        &mut sniffer,
                        &mut accounts,
                        &mut active_uid,
                        &mut pending_inventory,
                        &game_data,
                        &args.export_dir,
                    ) {
                        tracing::error!(%error, "Unable to process captured packet");
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "Packet capture stopped; restarting");
                    break;
                }
            }
        }
        drop(capture);
        sleep(CAPTURE_RETRY_DELAY).await;
    }
}

fn handle_packet(
    packet: Vec<u8>,
    sniffer: &mut GameSniffer,
    accounts: &mut HashMap<u32, AccountData>,
    active_uid: &mut Option<u32>,
    pending_inventory: &mut PendingInventory,
    game_data: &Arc<anime_game_data::AnimeGameData>,
    export_dir: &Path,
) -> Result<()> {
    let commands = match sniffer.receive_packet(packet) {
        Some(GamePacket::Connection(ConnectionPacket::HandshakeRequested)) => {
            *active_uid = None;
            *pending_inventory = PendingInventory::default();
            tracing::info!(
                target: "irminsul_pfsense::events",
                "New connection detected"
            );
            return Ok(());
        }
        Some(GamePacket::Connection(ConnectionPacket::Disconnected)) => {
            *active_uid = None;
            *pending_inventory = PendingInventory::default();
            return Ok(());
        }
        Some(GamePacket::Commands(commands)) => commands,
        _ => return Ok(()),
    };

    for command in commands {
        let player_identity = parse_player_identity(&command);
        let packet_uid = player_identity
            .as_ref()
            .map(|(uid, _)| *uid)
            .or_else(|| parse_packet_head_uid(&command));

        if let Some(uid) = packet_uid {
            *active_uid = Some(uid);

            let account = account_for_uid(accounts, uid, game_data);
            if let Some((_, name)) = player_identity {
                if account.name.as_ref() != Some(&name) {
                    store_latest_account_name(export_dir, uid, &name)?;
                    tracing::info!(
                        target: "irminsul_pfsense::events",
                        uid,
                        account_name = %name,
                        "Account identified"
                    );
                    account.name = Some(name);
                }
            }

            if let Some(avatars) = pending_inventory.avatars.take() {
                account.player_data.process_characters(&avatars);
                account.has_characters = true;
            }
            if let Some(items) = pending_inventory.items.take() {
                account.player_data.process_items(&items);
                account.has_items = true;
            }
            store_export_if_ready(export_dir, uid, account)?;
        }

        let avatars = matches_avatar_packet(&command);
        let items = matches_item_packet(&command);
        if avatars.is_none() && items.is_none() {
            continue;
        }

        let Some(uid) = *active_uid else {
            if let Some(avatars) = avatars {
                pending_inventory.avatars = Some(avatars);
            }
            if let Some(items) = items {
                pending_inventory.items = Some(items);
            }
            continue;
        };

        let account = account_for_uid(accounts, uid, game_data);

        if let Some(avatars) = avatars {
            account.player_data.process_characters(&avatars);
            account.has_characters = true;
        }
        if let Some(items) = items {
            account.player_data.process_items(&items);
            account.has_items = true;
        }

        store_export_if_ready(export_dir, uid, account)?;
    }

    Ok(())
}

fn account_for_uid<'a>(
    accounts: &'a mut HashMap<u32, AccountData>,
    uid: u32,
    game_data: &Arc<anime_game_data::AnimeGameData>,
) -> &'a mut AccountData {
    accounts.entry(uid).or_insert_with(|| AccountData {
        player_data: PlayerData::new_shared(Arc::clone(game_data)),
        has_characters: false,
        has_items: false,
        name: None,
    })
}

fn store_export_if_ready(export_dir: &Path, uid: u32, account: &AccountData) -> Result<()> {
    if account.has_characters && account.has_items {
        let json = account
            .player_data
            .export_genshin_optimizer(&ExportSettings::default())?;
        store_latest_export(export_dir, uid, &json)?;
        tracing::info!(
            target: "irminsul_pfsense::events",
            uid,
            account_name = account.name.as_deref().unwrap_or(""),
            "Artifact data gathered"
        );
    }
    Ok(())
}

fn parse_packet_head_uid(command: &GameCommand) -> Option<u32> {
    let header_len = usize::from(command.header_len);
    let header = command.proto_data.get(..header_len)?;
    let mut header_command = command.clone();
    header_command.proto_data = header.to_vec();
    header_command
        .parse_proto::<PacketHead>()
        .ok()
        .map(|packet_head| packet_head.user_id)
        .filter(|uid| *uid != 0)
}

fn parse_player_identity(command: &GameCommand) -> Option<(u32, String)> {
    // PlayerDataNotify (20401) carries the authoritative player UID and nickname
    // in its field 14 PlayerData message. PacketHead.user_id is not populated in
    // the server notifications that arrive with the inventory.
    const PLAYER_DATA_NOTIFY: u16 = 20401;
    if command.command_id != PLAYER_DATA_NOTIFY {
        return None;
    }

    let header_len = usize::from(command.header_len);
    let body = command.proto_data.get(header_len..)?;
    let notification = Unk::parse_from_bytes(body).ok()?;
    let player_data = unknown_bytes(&notification, 14)?;
    let player_data = Unk::parse_from_bytes(player_data).ok()?;
    let uid = u32::try_from(unknown_varint(&player_data, 1)?).ok()?;
    if uid == 0 {
        return None;
    }

    let name_bytes = unknown_bytes(&player_data, 2)?;
    let name = std::str::from_utf8(name_bytes).ok()?;
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return None;
    }

    // The same UID also appears as a length-delimited varint in field 5. Check
    // it when present to avoid accepting a partial or mismatched message.
    let outer_uid = unknown_bytes(&notification, 5).and_then(decode_single_varint);
    if outer_uid.is_some_and(|outer_uid| outer_uid != u64::from(uid)) {
        return None;
    }

    Some((uid, name.to_owned()))
}

fn unknown_bytes<'a>(message: &'a Unk, field_number: u32) -> Option<&'a [u8]> {
    match message.unknown_fields().get(field_number)? {
        UnknownValueRef::LengthDelimited(bytes) => Some(bytes),
        _ => None,
    }
}

fn unknown_varint(message: &Unk, field_number: u32) -> Option<u64> {
    match message.unknown_fields().get(field_number)? {
        UnknownValueRef::Varint(value) => Some(value),
        _ => None,
    }
}

fn decode_single_varint(data: &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for (index, byte) in data.iter().copied().enumerate() {
        let shift = index * 7;
        if shift >= 64 {
            return None;
        }
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return (index + 1 == data.len()).then_some(value);
        }
    }
    None
}

fn prepare_export_dir(export_dir: &Path) -> Result<()> {
    fs::create_dir_all(export_dir)
        .with_context(|| format!("Unable to create export directory {}", export_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(export_dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn store_latest_export(export_dir: &Path, uid: u32, json: &str) -> Result<()> {
    let output_path = export_dir.join(format!("{uid}.json"));
    let temporary_path = export_dir.join(format!(".{uid}.{}.tmp", std::process::id()));

    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options
        .open(&temporary_path)
        .with_context(|| format!("Unable to create temporary export for UID {uid}"))?;
    file.write_all(json.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary_path, &output_path)
        .with_context(|| format!("Unable to replace latest export for UID {uid}"))?;
    Ok(())
}

fn store_latest_account_name(export_dir: &Path, uid: u32, name: &str) -> Result<()> {
    let output_path = export_dir.join(format!("{uid}.name"));
    let temporary_path = export_dir.join(format!(".{uid}.name.{}.tmp", std::process::id()));

    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options
        .open(&temporary_path)
        .with_context(|| format!("Unable to create temporary account name for UID {uid}"))?;
    file.write_all(name.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary_path, &output_path)
        .with_context(|| format!("Unable to replace account name for UID {uid}"))?;
    Ok(())
}

fn load_game_data() -> Result<anime_game_data::AnimeGameData> {
    static DATABASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/game_data.json"));
    anime_game_data::AnimeGameData::new_from_reader(DATABASE)
        .context("Unable to load embedded game data")
}

fn load_keys() -> Result<HashMap<u16, Vec<u8>>> {
    let keys: HashMap<u16, String> = serde_json::from_slice(include_bytes!("../keys/gi.json"))?;
    keys.iter()
        .map(|(key, value)| {
            BASE64_STANDARD
                .decode(value)
                .map(|decoded| (*key, decoded))
                .map_err(|error| anyhow!(error))
        })
        .collect()
}
