//! What can go wrong with outputs and captures.

use jq_i18n::Detail;

#[derive(Debug)]
pub enum AudioError {
    HostUnavailable {
        name: String,
        available: String,
    },
    NoDefaultDevice,
    DeviceNotFound(String),
    UnsupportedFormat(String),
    Cpal(cpal::Error),
    Stopped,
    /// It does not come back from opening or closing the device.
    DriverHangs,
    Channels,
    NoDefaultInput,
    InputNotFound(String),
    /// The system lets the program have no audio inputs.
    InputDenied,
    /// The output's ASIO driver runs without its inputs, see [`OutputSpec::asio_inputs`](crate::OutputSpec::asio_inputs).
    AsioInputsClosed,
    /// Another ASIO driver is loaded; there can be only one.
    AsioOtherDriver(String),
    /// The output's ASIO driver is not running, and has precedence.
    AsioOutputDown,
    /// What programs play cannot be captured on this system.
    NoProgramCapture,
    /// This Windows is too old for it.
    ProgramCaptureTooOld,
    ProgramNotRunning(String),
    /// It is this program itself.
    ProgramOwn,
    /// It has started this program, which would be captured with it.
    ProgramParent(String),
    /// The system refuses, and why.
    ProgramCapture(String),
}

impl AudioError {
    /// For the UI, which words it.
    pub fn detail(&self) -> Detail {
        match self {
            Self::HostUnavailable { name, available } => {
                Detail::AudioHostUnavailable { name: name.clone(), available: available.clone() }
            }
            Self::NoDefaultDevice => Detail::AudioNoDefaultDevice,
            Self::DeviceNotFound(name) => Detail::AudioDeviceNotFound { name: name.clone() },
            Self::UnsupportedFormat(format) => Detail::AudioUnsupportedFormat { format: format.clone() },
            Self::Cpal(e) => Detail::AudioCpal { error: e.to_string() },
            Self::Stopped => Detail::AudioStopped,
            Self::DriverHangs => Detail::AudioDriverHangs,
            Self::Channels => Detail::AudioChannels,
            Self::NoDefaultInput => Detail::AudioNoDefaultInput,
            Self::InputNotFound(name) => Detail::AudioInputNotFound { name: name.clone() },
            Self::InputDenied => Detail::AudioInputDenied,
            Self::AsioInputsClosed => Detail::AudioAsioInputsClosed,
            Self::AsioOtherDriver(name) => Detail::AudioAsioOtherDriver { name: name.clone() },
            Self::AsioOutputDown => Detail::AudioAsioOutputDown,
            Self::NoProgramCapture => Detail::AudioNoProgramCapture,
            Self::ProgramCaptureTooOld => Detail::AudioProgramCaptureTooOld,
            Self::ProgramNotRunning(name) => Detail::AudioProgramNotRunning { name: name.clone() },
            Self::ProgramOwn => Detail::AudioProgramOwn,
            Self::ProgramParent(name) => Detail::AudioProgramParent { name: name.clone() },
            Self::ProgramCapture(error) => Detail::AudioProgramCapture { error: error.clone() },
        }
    }
}

/// For logs; the UI words [`AudioError::detail`].
impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail())
    }
}

impl std::error::Error for AudioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cpal(e) => Some(e),
            _ => None,
        }
    }
}

impl From<cpal::Error> for AudioError {
    fn from(e: cpal::Error) -> Self {
        Self::Cpal(e)
    }
}
