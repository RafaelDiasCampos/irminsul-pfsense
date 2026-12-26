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
use tracing_subscriber::prelude::*;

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

    /// UID to use when neither the packet header nor player identity message provides one.
    #[arg(long)]
    fallback_uid: Option<u32>,

    /// Print verbose diagnostics to stderr; repeat for trace-level output.
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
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
    let args = Args::parse();
    init_logging(args.verbose);

    if args.fallback_uid == Some(0) {
        return Err(anyhow!("fallback UID must be nonzero"));
    }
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
                        args.fallback_uid,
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

fn init_logging(verbose: u8) {
    let appender = tracing_appender::rolling::never("/var/log", "irminsul.log");
    let file_layer = tracing_subscriber::fmt::layer()
        .compact()
        .with_writer(appender)
        .with_ansi(false)
        .with_target(false)
        .with_filter(EnvFilter::new(
            "off,irminsul_pfsense::events=info,irminsul_pfsense::player_data=warn",
        ));
    let subscriber = tracing_subscriber::registry().with(file_layer);

    if verbose == 0 {
        subscriber.init();
    } else {
        let console_filter = if verbose == 1 { "debug" } else { "trace" };
        let console_layer = tracing_subscriber::fmt::layer()
            .compact()
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_target(true)
            .with_filter(EnvFilter::new(console_filter));
        subscriber.with(console_layer).init();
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
    fallback_uid: Option<u32>,
) -> Result<()> {
    let commands = match sniffer.receive_packet(packet) {
        Some(GamePacket::Connection(ConnectionPacket::HandshakeRequested)) => {
            let reusing_uid = active_uid.is_some();
            if active_uid.is_none() {
                *active_uid = fallback_uid;
            }
            *pending_inventory = PendingInventory::default();
            tracing::info!(
                target: "irminsul_pfsense::events",
                "New connection detected"
            );
            if let Some(uid) = *active_uid {
                if reusing_uid {
                    tracing::info!(
                        target: "irminsul_pfsense::events",
                        uid,
                        "Reusing last known UID for this connection"
                    );
                } else {
                    tracing::info!(
                        target: "irminsul_pfsense::events",
                        uid,
                        "Using configured fallback UID"
                    );
                }
            }
            return Ok(());
        }
        Some(GamePacket::Connection(ConnectionPacket::Disconnected)) => {
            if active_uid.is_none() {
                *active_uid = fallback_uid;
            }
            *pending_inventory = PendingInventory::default();
            return Ok(());
        }
        Some(GamePacket::Commands(commands)) => commands,
        _ => return Ok(()),
    };

    for command in commands {
        if command.command_id == 3249 {
            tracing::debug!("AvatarDataNotify command received");
        } else if command.command_id == 28546 {
            tracing::debug!("PlayerStoreNotify command received");
        }

        let player_identity = parse_player_identity(&command);
        let identity_notification_received = player_identity.is_some();
        let player_name = parse_player_name(&command);
        let packet_uid = player_identity
            .as_ref()
            .map(|(uid, _)| *uid)
            .or_else(|| parse_packet_head_uid(&command))
            .or_else(|| player_name.as_ref().and(*active_uid));

        if let Some(uid) = packet_uid {
            let uid_changed = *active_uid != Some(uid);
            *active_uid = Some(uid);

            let account = account_for_uid(accounts, uid, game_data);
            let account_name = player_identity
                .as_ref()
                .and_then(|(_, name)| name.clone())
                .or(player_name);
            if let Some(name) = account_name {
                if account.name.as_ref() != Some(&name) {
                    store_latest_account_name(export_dir, uid, &name)?;
                    account.name = Some(name);
                }
            }

            if uid_changed || identity_notification_received {
                tracing::info!(
                    target: "irminsul_pfsense::events",
                    uid,
                    account_name = account.name.as_deref().unwrap_or(""),
                    "Account identified"
                );
            }

            if uid_changed {
                if let Some(avatars) = pending_inventory.avatars.as_deref() {
                    account.player_data.process_characters(avatars);
                    account.has_characters = true;
                }
                if let Some(items) = pending_inventory.items.as_deref() {
                    account.player_data.process_items(items);
                    account.has_items = true;
                }
            }
            store_export_if_ready(export_dir, uid, account)?;
        }

        let avatars = matches_avatar_packet(&command);
        let items = matches_item_packet(&command);
        if command.command_id == 3249 {
            match avatars.as_ref() {
                Some(avatars) => tracing::debug!(count = avatars.len(), "Avatar inventory decoded"),
                None => tracing::warn!("AvatarDataNotify did not decode to a usable inventory"),
            }
        } else if command.command_id == 28546 {
            match items.as_ref() {
                Some(items) => tracing::debug!(count = items.len(), "Item inventory decoded"),
                None => tracing::warn!("PlayerStoreNotify did not decode to a usable inventory"),
            }
        }
        if avatars.is_none() && items.is_none() {
            continue;
        }

        if let Some(avatars) = avatars.as_ref() {
            pending_inventory.avatars = Some(avatars.clone());
        }
        if let Some(items) = items.as_ref() {
            pending_inventory.items = Some(items.clone());
        }

        let Some(uid) = *active_uid else {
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

fn parse_player_identity(command: &GameCommand) -> Option<(u32, Option<String>)> {
    // In protocol 7.3, WorldPlayerInfoNotify carries the player's UID list in
    // field 1 and OnlinePlayerInfo messages in field 4. PlayerDataNotify only
    // carries the nickname; it does not carry the UID.
    const WORLD_PLAYER_INFO_NOTIFY: u16 = 2548;
    if command.command_id != WORLD_PLAYER_INFO_NOTIFY {
        return None;
    }

    let header_len = usize::from(command.header_len);
    let body = command.proto_data.get(header_len..)?;
    let world_info = Unk::parse_from_bytes(body).ok()?;

    let mut player_uids = Vec::new();
    let mut online_players = Vec::new();
    for (field_number, value) in world_info.unknown_fields().iter() {
        match (field_number, value) {
            (1, UnknownValueRef::Varint(uid)) => player_uids.push(u32::try_from(uid).ok()?),
            (1, UnknownValueRef::LengthDelimited(bytes)) => {
                let decoded = decode_packed_varints(bytes)?
                    .into_iter()
                    .map(u32::try_from)
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .ok()?;
                player_uids.extend(decoded);
            }
            (4, UnknownValueRef::LengthDelimited(bytes)) => {
                let player = Unk::parse_from_bytes(bytes).ok()?;
                let uid = u32::try_from(unknown_varint(&player, 1)?).ok()?;
                let name = std::str::from_utf8(unknown_bytes(&player, 2)?).ok()?;
                if uid != 0
                    && !name.is_empty()
                    && name.len() <= 256
                    && !name.chars().any(char::is_control)
                {
                    online_players.push((uid, name.to_owned()));
                }
            }
            _ => {}
        }
    }

    player_uids.retain(|uid| *uid != 0);
    player_uids.sort_unstable();
    player_uids.dedup();

    // Do not guess which account owns the inventory when the world lists
    // multiple players. A single UID in the packet is unambiguous; if field 1
    // is absent, one OnlinePlayerInfo entry is also sufficient.
    let uid = match player_uids.as_slice() {
        [uid] => *uid,
        [] => match online_players.as_slice() {
            [(uid, _)] => *uid,
            _ => return None,
        },
        _ => return None,
    };

    let name = online_players
        .into_iter()
        .find_map(|(player_uid, name)| (player_uid == uid).then_some(name));
    Some((uid, name))
}

fn parse_player_name(command: &GameCommand) -> Option<String> {
    const PLAYER_DATA_NOTIFY: u16 = 28404;
    if command.command_id != PLAYER_DATA_NOTIFY {
        return None;
    }

    let header_len = usize::from(command.header_len);
    let body = command.proto_data.get(header_len..)?;
    let notification = Unk::parse_from_bytes(body).ok()?;
    let name = std::str::from_utf8(unknown_bytes(&notification, 14)?).ok()?;
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.to_owned())
}

fn decode_packed_varints(data: &[u8]) -> Option<Vec<u64>> {
    let mut values = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let mut value = 0u64;
        let mut complete = false;
        for index in 0..10 {
            let byte = *data.get(offset)?;
            offset += 1;
            if index == 9 && byte > 1 {
                return None;
            }
            value |= u64::from(byte & 0x7f) << (index * 7);
            if byte & 0x80 == 0 {
                complete = true;
                break;
            }
        }
        if !complete {
            return None;
        }
        values.push(value);
    }
    Some(values)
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
