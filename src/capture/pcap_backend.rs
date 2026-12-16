use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use async_trait::async_trait;
use etherparse::{SlicedPacket, TransportSlice};
use pcap::{Active, Capture, ConnectionStatus, Device, Linktype};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::capture::{CaptureBackend, CaptureError, PORT_RANGE, Result};

pub struct PcapBackend {
    packet_rx: UnboundedReceiver<Result<Vec<u8>>>,
}

const DUPLICATE_PACKET_WINDOW: Duration = Duration::from_millis(10);

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct PacketSignature {
    server_to_client: bool,
    server_port: u16,
    payload: Vec<u8>,
}

#[derive(Default)]
struct RecentPackets {
    seen: HashMap<PacketSignature, Instant>,
    expirations: VecDeque<(Instant, PacketSignature)>,
}

impl RecentPackets {
    fn is_duplicate(&mut self, packet: &[u8]) -> bool {
        let Some(signature) = Self::signature(packet) else {
            return false;
        };

        let now = Instant::now();
        loop {
            let expired = self
                .expirations
                .front()
                .is_some_and(|(expires_at, _)| *expires_at <= now);
            if !expired {
                break;
            }
            let (expires_at, signature) = self.expirations.pop_front().unwrap();
            if self.seen.get(&signature) == Some(&expires_at) {
                self.seen.remove(&signature);
            }
        }

        if self.seen.contains_key(&signature) {
            return true;
        }

        let expires_at = now + DUPLICATE_PACKET_WINDOW;
        self.seen.insert(signature.clone(), expires_at);
        self.expirations.push_back((expires_at, signature));
        false
    }

    fn signature(packet: &[u8]) -> Option<PacketSignature> {
        let packet = SlicedPacket::from_ethernet(packet).ok()?;
        let Some(TransportSlice::Udp(udp)) = packet.transport else {
            return None;
        };
        let header = udp.to_header();
        let server_to_client = (PORT_RANGE.0..=PORT_RANGE.1).contains(&header.source_port);

        Some(PacketSignature {
            server_to_client,
            server_port: if server_to_client {
                header.source_port
            } else {
                header.destination_port
            },
            payload: udp.payload().to_vec(),
        })
    }
}

impl PcapBackend {
    fn get_device_identifier(device: &Device) -> String {
        format!(
            "{} (desc {})",
            device.name,
            device.desc.as_deref().unwrap_or("None")
        )
    }

    fn should_capture_on_device(device: &Device) -> bool {
        // Some platforms (including FreeBSD) report interface status as
        // unknown even when the interface is active. Keep those devices in
        // the capture set; the BPF filter below still limits traffic to the
        // game's UDP ports.
        device.flags.connection_status != ConnectionStatus::Disconnected
    }

    pub fn new() -> Result<Self> {
        // 1. Find all devices
        let devices = Device::list().map_err(|e| CaptureError::Capture {
            has_captured: false,
            error: e.into(),
        })?;

        tracing::info!("Found {} available devices", devices.len());
        for (i, device) in devices.iter().enumerate() {
            tracing::info!(
                "Available device {}/{}: {}, details: {:?}",
                i + 1,
                devices.len(),
                PcapBackend::get_device_identifier(device),
                device
            );
        }

        // 2. Try to set up capture on all of them (we expect some of them to fail)
        let mut successful_captures = Vec::new();
        let filter_expression = format!("udp and portrange {}-{}", PORT_RANGE.0, PORT_RANGE.1);

        for device in devices {
            if !Self::should_capture_on_device(&device) {
                tracing::info!(
                    "Excluded device {} from capture",
                    PcapBackend::get_device_identifier(&device)
                );
                continue;
            }

            match Self::setup_device_capture(device, &filter_expression) {
                Ok(Some(capture)) => {
                    successful_captures.push(capture);
                }
                Ok(None) => {}
                Err(_) => {
                    // Ignore; we probably shouldn't have captured on that device anyways
                }
            }
        }

        // 3. Handle capture results
        if successful_captures.is_empty() {
            return Err(CaptureError::Capture {
                has_captured: false,
                error: anyhow!("No capture device available"),
            });
        }

        tracing::info!("Capturing on {} devices:", successful_captures.len());
        for (i, (device_identifier, _)) in successful_captures.iter().enumerate() {
            tracing::info!(
                "Capture device {}/{}: {}",
                i + 1,
                successful_captures.len(),
                device_identifier
            );
        }

        // 4. Set up packet loops for each successful capture
        let (packet_tx, packet_rx) = mpsc::unbounded_channel();
        let recent_packets = Arc::new(Mutex::new(RecentPackets::default()));

        for (device_identifier, capture) in successful_captures {
            let packet_tx = packet_tx.clone();
            let recent_packets = Arc::clone(&recent_packets);
            std::thread::spawn(move || {
                Self::packet_loop(capture, packet_tx, device_identifier, recent_packets)
            });
        }

        Ok(Self { packet_rx })
    }

    fn setup_device_capture(
        device: Device,
        filter_expression: &str,
    ) -> Result<Option<(String, Capture<Active>)>> {
        let device_identifier = Self::get_device_identifier(&device);

        let mut capture = Capture::from_device(device)
            .map_err(|e| CaptureError::Capture {
                has_captured: false,
                error: e.into(),
            })?
            .immediate_mode(true)
            .open()
            .map_err(|e| CaptureError::Capture {
                has_captured: false,
                error: e.into(),
            })?;

        if capture.get_datalink() != Linktype::ETHERNET {
            tracing::info!(
                "Excluded device {} from capture (unsupported link type {:?})",
                device_identifier,
                capture.get_datalink()
            );
            return Ok(None);
        }

        capture
            .filter(filter_expression, true)
            .map_err(|e| CaptureError::Filter(e.into()))?;

        Ok(Some((device_identifier, capture)))
    }

    fn packet_loop(
        mut capture: Capture<Active>,
        packet_tx: UnboundedSender<Result<Vec<u8>>>,
        device_identifier: String,
        recent_packets: Arc<Mutex<RecentPackets>>,
    ) {
        let mut has_captured = false;
        loop {
            match capture.next_packet() {
                Ok(packet) => {
                    has_captured = true;
                    let duplicate = recent_packets
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .is_duplicate(packet.data);
                    if duplicate {
                        tracing::trace!(
                            device = %device_identifier,
                            "Ignored duplicate packet within the suppression window"
                        );
                        continue;
                    }

                    if packet_tx.send(Ok(packet.data.to_vec())).is_err() {
                        // If the `PcapBackend` is dropped, the receiver side will be dropped, and
                        // `send` will return an error.  This is a signal to terminate this thread.
                        tracing::info!(
                            "Packet loop for device {} ending (has_captured: {}): channel closed",
                            device_identifier,
                            has_captured
                        );
                        break;
                    }
                }
                Err(pcap::Error::TimeoutExpired) => {
                    // No packets arrived within the read timeout window (common on Windows/Npcap
                    // for idle devices); this is expected and not fatal, so keep polling.
                    continue;
                }
                Err(err) => {
                    tracing::info!(
                        "Packet loop for device {} ending (has_captured: {}): capture error: {}",
                        device_identifier,
                        has_captured,
                        err
                    );
                    let _ = packet_tx.send(Err(CaptureError::Capture {
                        has_captured,
                        error: err.into(),
                    }));
                    break;
                }
            }
        }
    }
}

#[async_trait]
impl CaptureBackend for PcapBackend {
    async fn next_packet(&mut self) -> Result<Vec<u8>> {
        match self.packet_rx.recv().await {
            Some(Ok(packet)) => Ok(packet),
            Some(Err(err)) => Err(err),
            None => Err(CaptureError::CaptureClosed),
        }
    }
}
