use crate::{ParseError, TelemetryFrame, fsm::FULL_SOC_PERCENT};

use core::fmt;
use core::fmt::Display;

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RawRegisterBlock {
    pub asset_id: u8,
    pub status_flags: u8,
    pub voltage_mv: u16,
    pub current_ma: i16,
    pub temp_deci_c: i16,
    pub soc_percent: u8,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ControlError {
    ExceedsMaxCapacity { max: i32, actual: i32 },
    NegativeGenerationTarget(i32),
}

impl core::error::Error for ControlError {}

impl Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExceedsMaxCapacity { max, actual } => {
                write!(f, "Provided kilowatt {actual} exceeds the capacity {max}")
            }
            Self::NegativeGenerationTarget(actual) => {
                write!(f, "Negative kilowatt-value provided {actual}")
            }
        }
    }
}

impl TryFrom<RawRegisterBlock> for TelemetryFrame {
    type Error = ParseError;

    fn try_from(reg_block: RawRegisterBlock) -> Result<Self, Self::Error> {
        if reg_block.soc_percent > FULL_SOC_PERCENT {
            return Err(ParseError::InvalidSoC(reg_block.soc_percent));
        }

        Ok(TelemetryFrame {
            asset_id: reg_block.asset_id,
            voltage_mv: reg_block.voltage_mv,
            current_ma: reg_block.current_ma,
            temp_deci_c: reg_block.temp_deci_c,
            soc_percent: reg_block.soc_percent,
        })
    }
}

pub trait GridAsset {
    fn asset_id(&self) -> u8;
    fn asset_type(&self) -> &'static str;
    fn poll_telemetry(&mut self) -> Result<TelemetryFrame, ParseError>;
    fn set_power_target_kw(&mut self, kilowatt: i32) -> Result<(), ControlError>;
}

pub struct BatteryBank {
    pub telemetry: TelemetryFrame,
    pub target_kw: i32,
    pub max_charge_kw: i32,
}

impl GridAsset for BatteryBank {
    fn asset_id(&self) -> u8 {
        self.telemetry.asset_id
    }

    fn asset_type(&self) -> &'static str {
        "BatteryBank"
    }

    fn poll_telemetry(&mut self) -> Result<TelemetryFrame, ParseError> {
        if self.telemetry.soc_percent > FULL_SOC_PERCENT {
            return Err(ParseError::InvalidSoC(self.telemetry.soc_percent));
        }
        Ok(self.telemetry)
    }

    fn set_power_target_kw(&mut self, kilowatt: i32) -> Result<(), ControlError> {
        if self.max_charge_kw < 0 || kilowatt.unsigned_abs() > self.max_charge_kw as u32 {
            return Err(ControlError::ExceedsMaxCapacity {
                max: self.max_charge_kw,
                actual: kilowatt,
            });
        }

        self.target_kw = kilowatt;
        Ok(())
    }
}

pub struct SolarInverter {
    pub telemetry: TelemetryFrame,
    pub curtailment_kw: i32,
}

impl GridAsset for SolarInverter {
    fn asset_id(&self) -> u8 {
        self.telemetry.asset_id
    }

    fn asset_type(&self) -> &'static str {
        "SolarInverter"
    }

    fn poll_telemetry(&mut self) -> Result<TelemetryFrame, ParseError> {
        if self.telemetry.soc_percent > FULL_SOC_PERCENT {
            return Err(ParseError::InvalidSoC(self.telemetry.soc_percent));
        }
        Ok(self.telemetry)
    }

    fn set_power_target_kw(&mut self, kilowatt: i32) -> Result<(), ControlError> {
        if kilowatt < 0 {
            return Err(ControlError::NegativeGenerationTarget(kilowatt));
        }

        self.curtailment_kw = kilowatt;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    extern crate alloc;
    use alloc::{boxed::Box, vec, vec::Vec};

    #[test]
    fn dynamic_dispatch() {
        let battery_bank = BatteryBank {
            telemetry: TelemetryFrame {
                asset_id: 7,
                voltage_mv: 48_250,
                current_ma: -12_500,
                temp_deci_c: 248,
                soc_percent: 85,
            },
            target_kw: 70,
            max_charge_kw: 100,
        };

        let solar_inverter = SolarInverter {
            telemetry: TelemetryFrame {
                asset_id: 7,
                voltage_mv: 10_000,
                current_ma: -500,
                temp_deci_c: 100,
                soc_percent: 70,
            },
            curtailment_kw: 100,
        };

        let power_grids: Vec<Box<dyn GridAsset>> =
            vec![Box::new(battery_bank), Box::new(solar_inverter)];

        assert_eq!(power_grids[0].asset_type(), "BatteryBank");
        assert_eq!(power_grids[1].asset_type(), "SolarInverter");
    }

    #[test]
    fn raw_registry_block() {
        let reg = RawRegisterBlock {
            asset_id: 7,
            status_flags: 10,
            voltage_mv: 48_250,
            current_ma: -12_500,
            temp_deci_c: 248,
            soc_percent: 85,
        };

        assert_eq!(core::mem::size_of::<RawRegisterBlock>(), 10); // total size of data should be 10 bytes
        assert_eq!(core::mem::align_of::<RawRegisterBlock>(), 2); // alignment of 2 bytes

        assert_eq!(
            TelemetryFrame::try_from(reg),
            Ok(TelemetryFrame {
                asset_id: 7,
                voltage_mv: 48_250,
                current_ma: -12_500,
                temp_deci_c: 248,
                soc_percent: 85,
            })
        );
    }

    #[test]
    fn battery_rejects_minimum_integer_target() {
        let mut battery = BatteryBank {
            telemetry: TelemetryFrame {
                asset_id: 1,
                voltage_mv: 48_000,
                current_ma: 0,
                temp_deci_c: 200,
                soc_percent: 50,
            },
            target_kw: 0,
            max_charge_kw: 100,
        };

        assert_eq!(
            battery.set_power_target_kw(i32::MIN),
            Err(ControlError::ExceedsMaxCapacity {
                max: 100,
                actual: i32::MIN,
            })
        );
    }
}
