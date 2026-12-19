use serde::{Deserialize, Serialize};
pub mod remote;

pub const MAX_AUDIO_BYTES: usize = 16_384;
pub const MEDIA_QUEUE_FRAMES: usize = 8;
pub const MAX_TRANSCRIPT_BYTES: usize = 32_768;

pub const ORCHESTRATOR_CHAT_PREFIX: &str = "voice-orchestrator-";
pub const ORCHESTRATOR_CHAT_TITLE: &str = "Voice session";
pub const DEFAULT_VOICES: &[&str] = &[
    "juniper", "maple", "spruce", "ember", "vale", "breeze", "arbor", "sol", "cove",
];

pub fn is_orchestrator_chat(chat_id: &str) -> bool {
    chat_id.starts_with(ORCHESTRATOR_CHAT_PREFIX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoiceRejection {
    Disabled,
    Unsupported,
    RemoteHost,
    WrongHarness,
    ChatgptRequired,
    IncludedUsageUnavailable,
    CreditExclusionUnverified,
    AudioFormatUnverified,
    DuplexUnverified,
    Busy,
    InvalidLease,
    StaleGeneration,
    Overflow,
    DeviceUnavailable,
    MicrophonePermissionDenied,
    MicrophoneMetadataMissing,
    Protocol,
    NativeRuntimeUnavailable,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceEligibility {
    pub available: bool,
    #[serde(default)]
    pub reason: Option<VoiceRejection>,
    #[serde(default)]
    pub ordinary_usage_allowed: Option<bool>,
    pub credits_excluded: bool,
    #[serde(default)]
    pub format: Option<VoiceFormat>,
    #[serde(default)]
    pub duplex_verified: bool,
    #[serde(default)]
    pub native_webrtc: bool,
    #[serde(default)]
    pub voices: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoicePhase {
    #[default]
    Closed,
    Checking,
    Starting,
    Active,
    Stopping,
    Failed,
}
impl VoicePhase {
    pub fn replaces_composer(self) -> bool {
        matches!(self, Self::Starting | Self::Active | Self::Stopping)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoiceWork {
    #[default]
    Idle,
    Working,
    AwaitingInput,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSnapshot {
    pub session_id: String,
    pub chat_id: String,
    pub generation: u64,
    pub phase: VoicePhase,
    pub muted: bool,
    pub playing: bool,
    pub work: VoiceWork,
    #[serde(default)]
    pub reason: Option<VoiceRejection>,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub voices: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceLease {
    pub session_id: String,
    pub generation: u64,
    pub token: String,
}
impl std::fmt::Debug for VoiceLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceLease")
            .field("session_id", &self.session_id)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoiceEncoding {
    Pcm16Le,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceFormat {
    pub encoding: VoiceEncoding,
    pub sample_rate: u32,
    pub channels: u16,
}
impl VoiceFormat {
    pub fn validate(&self, bytes: usize) -> bool {
        self.sample_rate == 24_000
            && self.channels == 1
            && bytes > 0
            && bytes <= MAX_AUDIO_BYTES
            && bytes.is_multiple_of(2)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceFrame {
    pub generation: u64,
    pub sequence: u64,
    pub format: VoiceFormat,
    pub data: String,
    #[serde(default)]
    pub item_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoiceRole {
    User,
    Assistant,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTranscript {
    pub session_id: String,
    pub item_id: String,
    pub role: VoiceRole,
    pub text: String,
    #[serde(default)]
    pub promoted_message_id: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum VoiceEvent {
    Snapshot {
        snapshot: VoiceSnapshot,
    },
    Audio {
        frame: VoiceFrame,
    },
    Partial {
        generation: u64,
        #[serde(default)]
        item_id: Option<String>,
        text: String,
    },
    Final {
        transcript: VoiceTranscript,
    },
    InvalidatePlayout {
        generation: u64,
        item_id: String,
    },
    Levels {
        generation: u64,
        microphone: u16,
        speaker: u16,
    },
    Closed {
        generation: u64,
        reason: Option<VoiceRejection>,
    },
}
