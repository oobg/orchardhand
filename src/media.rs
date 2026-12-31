//! Opens the CoreDevice screen stream that iOS 27 requires before it accepts
//! touches and keys from a computer. Tap feedback and people who watch use
//! this same stream.
//!
//! Adapted from `tools/src/coredevice_stream.rs` in jkcoxson/idevice.
//! MIT License, see LICENSES/idevice.txt.

use std::{pin::Pin, sync::Arc, time::Duration};

use idevice::{
    IdeviceError, ReadWrite, RsdService,
    core_device::{
        CallInfoBlob, DisplayServiceClient, build_screen_audio_offer, build_screen_video_offer,
        build_start_audio_parameters, build_start_video_parameters,
    },
    rsd::RsdHandshake,
    tcp::handle::{AdapterHandle, UdpSocketHandle},
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::phone::Error;

/// What Apple's own client sends. A larger mask makes the device reject the video.
const CLIENT_SUPPORTED_FEATURES: u64 = 140;
const MAIN_DISPLAY: i64 = 1;
pub(crate) const INPUT_DELAY: Duration = Duration::from_millis(300);

pub enum Packet {
    Video {
        data: Vec<u8>,
        /// The port of the iPhone that it came from.
        port: u16,
    },
    Audio,
}

pub struct Stream {
    client: DisplayServiceClient<Box<dyn ReadWrite>>,
    /// Closing these ports ends the stream.
    audio: UdpSocketHandle,
    // This is a userspace port inside the TCP tunnel. The adapter
    // independently drains UDP into an unbounded channel. There is no
    // kernel UDP receive buffer to tune on this path.
    video: Arc<UdpSocketHandle>,
    reply: Option<tokio_util::task::AbortOnDropHandle<()>>,
    first: Option<Packet>,
    /// What the iPhone was told to call the receiver of the video.
    pub id: u32,
}

impl Stream {
    /// iOS accepts input only once the stream runs, which video data proves.
    pub async fn wait_until_live(&mut self) {
        self.wait_for_video().await;
        sleep(INPUT_DELAY).await;
    }

    pub(crate) async fn wait_for_video(&mut self) {
        // Without any video in time, still try: the input may work.
        // The first datagram can contain the only copy of the HEVC parameters.
        if let Ok(Ok(p)) = timeout(Duration::from_secs(3), self.video.recv()).await {
            self.first = Some(Packet::Video {
                data: p.data,
                port: p.source_port,
            });
        }
    }

    /// The next packet, or `None` once the stream is closed. A stream that stays
    /// open needs this, because unread packets pile up in memory.
    pub async fn next(&mut self) -> Option<Packet> {
        if self.first.is_some() {
            return self.first.take();
        }
        tokio::select! {
            packet = self.video.recv() => packet.ok().map(|p| Packet::Video {
                data: p.data,
                port: p.source_port,
            }),
            packet = self.audio.recv() => packet.ok().map(|_| Packet::Audio),
        }
    }

    /// Ask the iPhone for something about the video. Nothing depends on it. That it
    /// listens on the port where the video comes from is not tested yet.
    pub fn answer(&mut self, port: u16, data: Vec<u8>) {
        // Never wait for the tunnel writer in the receive loop. Only
        // the most recent key request matters, even on a stalled tunnel.
        let video = self.video.clone();
        self.reply = Some(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
            async move {
                let _ = timeout(Duration::from_millis(100), video.send_to(port, data)).await;
            },
        )));
    }

    pub async fn stop(mut self) {
        // Input is not acknowledged. Closing at once can overtake it on a slow
        // connection, and iOS then drops it.
        sleep(Duration::from_millis(700)).await;
        // The input was already delivered, so a failed stop is not a failed input.
        let _ = self.client.stop_media_stream().await;
    }
}

/// Open a service so that the wait can move between threads, which the library's
/// own `connect_rsd` does not promise.
pub fn open_service<'a, S: RsdService + Send + 'static>(
    adapter: &'a mut AdapterHandle,
    rsd: &'a RsdHandshake,
) -> Pin<Box<dyn Future<Output = Result<S, IdeviceError>> + Send + 'a>> {
    Box::pin(async move {
        let port = rsd
            .services
            .get(&*S::rsd_service_name())
            .ok_or(IdeviceError::ServiceNotFound)?
            .port;
        let stream = adapter.connect(port).await?;
        S::from_stream(Box::new(stream)).await
    })
}

pub async fn start(
    adapter: &mut AdapterHandle,
    rsd: &RsdHandshake,
) -> crate::phone::Result<Stream> {
    let refused = |step: &str, e: &dyn std::fmt::Debug| {
        Error::Device(format!("could not open the screen stream ({step}): {e:?}"))
    };
    let mut client: DisplayServiceClient<Box<dyn ReadWrite>> = open_service(adapter, rsd)
        .await
        .map_err(|e| refused("display service", &e))?;
    let audio = adapter
        .bind_udp(0)
        .await
        .map_err(|e| refused("audio port", &e))?;
    let video = adapter
        .bind_udp(0)
        .await
        .map_err(|e| refused("video port", &e))?;
    let host = adapter.host_ip().to_string();
    let device = adapter.peer_ip().to_string();
    let call_info = CallInfoBlob {
        call_id: 0,
        client_version: 1,
        device_type: "Mac17,7".into(),
        framework_version: "2205.3.1".into(),
        os_version: "25F71".into(),
        device_name: None,
        audio_device_uid: None,
    };
    let new_id = || Uuid::new_v4().to_string().to_uppercase();
    let session = Uuid::new_v4();

    // Audio comes first: it creates the session that the video then joins.
    let offer =
        build_screen_audio_offer(&new_id(), &call_info).map_err(|e| refused("audio offer", &e))?;
    client
        .start_media_stream(build_start_audio_parameters(
            &host,
            audio.local_port(),
            &device,
            50000,
            offer,
            CLIENT_SUPPORTED_FEATURES,
            session,
        ))
        .await
        .map_err(|e| refused("audio", &e))?;
    let id = Uuid::new_v4().as_u128() as u32;
    let offer = build_screen_video_offer(&new_id(), &call_info, id)
        .map_err(|e| refused("video offer", &e))?;
    client
        .start_media_stream(build_start_video_parameters(
            &host,
            video.local_port(),
            &device,
            50001,
            offer,
            CLIENT_SUPPORTED_FEATURES,
            MAIN_DISPLAY,
            session,
        ))
        .await
        .map_err(|e| refused("video", &e))?;
    Ok(Stream {
        client,
        first: None,
        audio,
        video: Arc::new(video),
        reply: None,
        id,
    })
}
