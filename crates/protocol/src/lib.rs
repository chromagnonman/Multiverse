#![no_std]
// Frame Specification (12 bytes total, Big-Endian)

// Here is the exact wire layout we are parsing:

// Offset	Size	Field	Type	Constraints / Notes
// 0..2	    2B	    Magic Header	[u8; 2]	Must equal [0x56, 0x54] (b"VT")
// 2	    1B	    Version	        u8	Must equal 1
// 3	    1B	    Asset ID	    u8	Identifier of the battery/inverter
// 4..6	    2B	    Voltage (mV)	u16	Big-endian (u16::from_be_bytes)
// 6..8	    2B	    Current (mA)	i16	Big-endian (i16::from_be_bytes), signed
// 8..10	2B	    Temp (0.1 °C)	i16	Big-endian (i16::from_be_bytes), e.g. 255 = 25.5°C
// 10	    1B	    State of Charge	u8	Must be 0..=100 (%)
// 11	    1B	    Checksum	    u8	XOR of all preceding bytes (buf[0..11])
use core::fmt;
use core::fmt::Display;

pub mod devices;
pub mod fsm;

pub const FRAME_LEN: usize = 12;
pub const HEADER: [u8; 2] = *b"VT";
pub const PROTOCOL_VERSION: u8 = 1;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TelemetryFrame {
    pub asset_id: u8,
    pub voltage_mv: u16,
    pub current_ma: i16,
    pub temp_deci_c: i16,
    pub soc_percent: u8,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    InvalidLength { expected: usize, actual: usize },
    InvalidHeader([u8; 2]),
    UnsupportedVersion(u8),
    InvalidCheckSum { expected: u8, actual: u8 },
    InvalidSoC(u8),
}

impl Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength { expected, actual } => {
                write!(f, "Invalid length: expected {expected}, actual{actual}")
            }

            Self::InvalidHeader(header) => {
                write!(f, "Invalud header: {:02X?}", header)
            }

            Self::UnsupportedVersion(version) => {
                write!(f, "Unsupported version: {version}")
            }

            Self::InvalidCheckSum { expected, actual } => {
                write!(
                    f,
                    "Invalid checksum: expected 0x{expected:02X}, actual 0x{actual:02X}"
                )
            }

            Self::InvalidSoC(soc) => {
                write!(f, "Invalid State of charge: {soc}% must be(0..100)")
            }
        }
    }
}

impl core::error::Error for ParseError {}

impl TelemetryFrame {
    pub fn to_bytes(&self) -> [u8; FRAME_LEN] {
        let mut bytes: [u8; FRAME_LEN] = [0; 12];

        bytes[0] = HEADER[0];
        bytes[1] = HEADER[1];
        bytes[2] = PROTOCOL_VERSION;
        bytes[3] = self.asset_id;
        bytes[4..6].copy_from_slice(&self.voltage_mv.to_be_bytes());
        bytes[6..8].copy_from_slice(&self.current_ma.to_be_bytes());
        bytes[8..10].copy_from_slice(&self.temp_deci_c.to_be_bytes());
        bytes[10] = self.soc_percent;
        bytes[11] = bytes[0..11].iter().fold(0u8, |acc, &b| acc ^ b);
        bytes
    }
}

impl TryFrom<&[u8]> for TelemetryFrame {
    type Error = ParseError;

    fn try_from(buf: &[u8]) -> Result<Self, Self::Error> {
        let bytes: [u8; FRAME_LEN] = buf.try_into().map_err(|_| ParseError::InvalidLength {
            expected: FRAME_LEN,
            actual: buf.len(),
        })?;

        let expected_checksum = bytes[..FRAME_LEN - 1]
            .iter()
            .copied()
            .fold(0, |checksum, byte| checksum ^ byte);

        let actual_checksum = bytes[FRAME_LEN - 1];
        if actual_checksum != expected_checksum {
            return Err(ParseError::InvalidCheckSum {
                expected: expected_checksum,
                actual: actual_checksum,
            });
        }

        let header = [bytes[0], bytes[1]];
        if header != HEADER {
            return Err(ParseError::InvalidHeader(header));
        }

        let version = bytes[2];
        if version != PROTOCOL_VERSION {
            return Err(ParseError::UnsupportedVersion(version));
        }

        let soc_percent = bytes[10];
        if soc_percent > 100 {
            return Err(ParseError::InvalidSoC(soc_percent));
        }

        Ok(TelemetryFrame {
            asset_id: bytes[3],
            voltage_mv: u16::from_be_bytes([bytes[4], bytes[5]]),
            current_ma: i16::from_be_bytes([bytes[6], bytes[7]]),
            temp_deci_c: i16::from_be_bytes([bytes[8], bytes[9]]),
            soc_percent,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use ParseError::*;

    #[test]
    fn round_trip_valid_frame() {
        let frame = TelemetryFrame {
            asset_id: 7,
            voltage_mv: 48_250,
            current_ma: -12_500,
            temp_deci_c: 248,
            soc_percent: 85,
        };
        let bytes = frame.to_bytes();
        let parsed = TelemetryFrame::try_from(bytes.as_slice());
        assert_eq!(parsed, Ok(frame));
    }

    #[test]
    fn invalid_header_and_checksum() {
        let mut bytes = TelemetryFrame {
            asset_id: 7,
            voltage_mv: 48_250,
            current_ma: -12_500,
            temp_deci_c: 248,
            soc_percent: 85,
        }
        .to_bytes();
        bytes[1] = b'V';
        assert_eq!(
            TelemetryFrame::try_from(bytes.as_slice()),
            Err(InvalidCheckSum {
                expected: 142,
                actual: 140,
            })
        );

        bytes[FRAME_LEN - 1] = bytes[..FRAME_LEN - 1]
            .iter()
            .copied()
            .fold(0, |checksum, byte| checksum ^ byte);
        assert_eq!(
            TelemetryFrame::try_from(bytes.as_slice()),
            Err(InvalidHeader(*b"VV"))
        );
    }

    #[test]
    fn out_of_range_soc() {
        let frame = TelemetryFrame {
            asset_id: 7,
            voltage_mv: 48_250,
            current_ma: -12_500,
            temp_deci_c: 248,
            soc_percent: 101, // out of range
        }
        .to_bytes();

        assert_eq!(
            TelemetryFrame::try_from(frame.as_slice()),
            Err(InvalidSoC(101))
        );
    }

    #[test]
    fn invalid_version() {
        let mut frame = TelemetryFrame {
            asset_id: 7,
            voltage_mv: 48_250,
            current_ma: -12_500,
            temp_deci_c: 248,
            soc_percent: 100,
        }
        .to_bytes();

        frame[2] = 2; // Invalid version

        // Recalcuate to avoid checksum failure
        frame[FRAME_LEN - 1] = frame[..FRAME_LEN - 1]
            .iter()
            .copied()
            .fold(0, |checksum, byte| checksum ^ byte);

        assert_eq!(
            TelemetryFrame::try_from(frame.as_slice()),
            Err(UnsupportedVersion(2))
        )
    }

    #[test]
    fn invalid_length() {
        let bytes = [0; FRAME_LEN - 1];

        assert_eq!(
            TelemetryFrame::try_from(bytes.as_slice()),
            Err(InvalidLength {
                expected: FRAME_LEN,
                actual: FRAME_LEN - 1,
            })
        );
    }
}
