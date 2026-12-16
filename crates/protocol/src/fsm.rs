use crate::TelemetryFrame;

use core::fmt;
use core::fmt::Display;

const MAX_TEMPERATURE_DECI_C: i16 = 450;
const MIN_VOLTAGE_MV: u16 = 42_000;
const LOW_SOC_PERCENT: u8 = 10;
pub(crate) const FULL_SOC_PERCENT: u8 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultReason {
    Overtemperature { temp_deci_c: i16 },
    UnderVoltage { voltage_mv: u16 },
    CriticalLowSoc { soc_percent: u8 },
}

impl core::error::Error for FaultReason {}

impl Display for FaultReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overtemperature { temp_deci_c } => {
                write!(f, "Temperature is high: {temp_deci_c}")
            }

            Self::UnderVoltage { voltage_mv } => {
                write!(f, "Low voltage: {voltage_mv}")
            }

            Self::CriticalLowSoc { soc_percent } => {
                write!(f, "Low power, {soc_percent} remaining")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetState {
    Idle,
    Charging { target_kw: u16 },
    Discharging { target_kw: u16 },
    Faulted { reason: FaultReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    SetCharge { kw: u16 },
    SetDischarge { kw: u16 },
    Stop,
    ClearFault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionError {
    FaultedLockout(FaultReason), // Tried to send power command while faulted
    CannotChargeWhenFull(u8),
    CannotDischargeWhenEmpty(u8),
    ExceedsMaxPower { max_kw: u16, requested_kw: u16 },
    NotFaulted, // Tried to send clear fault command when asset isn't faulted
}

impl core::error::Error for TransitionError {}

impl Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FaultedLockout(reason) => {
                write!(f, "Tried to send command: {reason} when faulted")
            }

            Self::CannotChargeWhenFull(soc_percent) => {
                write!(f, "Current charge is at: {soc_percent} ")
            }

            Self::CannotDischargeWhenEmpty(soc_percent) => {
                write!(f, "Attempting to discharge an empty battery: {soc_percent}")
            }

            Self::ExceedsMaxPower {
                max_kw,
                requested_kw,
            } => {
                write!(f, "Requested kw {requested_kw} exceeds capacity: {max_kw}")
            }

            Self::NotFaulted => {
                write!(f, "Attempting to set clearfault when isn't faulted")
            }
        }
    }
}

#[derive(Debug)]
pub struct BatteryController {
    asset_state: AssetState,
    pub max_power_kw: u16,
    pub last_soc_percent: u8,
}

impl BatteryController {
    pub fn new(max_power_kw: u16, initial_soc_percent: u8) -> Self {
        Self {
            asset_state: AssetState::Idle,
            max_power_kw,
            last_soc_percent: initial_soc_percent,
        }
    }

    pub fn state(&self) -> AssetState {
        self.asset_state
    }

    pub fn on_telemetry(&mut self, frame: &TelemetryFrame) -> AssetState {
        if frame.temp_deci_c > MAX_TEMPERATURE_DECI_C {
            self.asset_state = AssetState::Faulted {
                reason: FaultReason::Overtemperature {
                    temp_deci_c: frame.temp_deci_c,
                },
            }
        } else if frame.voltage_mv < MIN_VOLTAGE_MV {
            self.asset_state = AssetState::Faulted {
                reason: FaultReason::UnderVoltage {
                    voltage_mv: frame.voltage_mv,
                },
            }
        } else if frame.soc_percent < LOW_SOC_PERCENT {
            self.asset_state = AssetState::Faulted {
                reason: FaultReason::CriticalLowSoc {
                    soc_percent: frame.soc_percent,
                },
            }
        } else {
            if matches!(self.asset_state, AssetState::Charging { .. })
                && frame.soc_percent >= FULL_SOC_PERCENT
            {
                self.asset_state = AssetState::Idle;
            } else if matches!(self.asset_state, AssetState::Discharging { .. })
                && frame.soc_percent <= LOW_SOC_PERCENT
            {
                self.asset_state = AssetState::Idle
            }
        }
        self.last_soc_percent = frame.soc_percent;
        self.asset_state
    }

    pub fn apply_command(&mut self, cmd: Command) -> Result<AssetState, TransitionError> {
        if let AssetState::Faulted { reason } = self.asset_state {
            return match cmd {
                Command::ClearFault => {
                    self.asset_state = AssetState::Idle;
                    Ok(AssetState::Idle)
                }
                _ => Err(TransitionError::FaultedLockout(reason)),
            };
        }

        match cmd {
            Command::Stop => {
                self.asset_state = AssetState::Idle;
                Ok(AssetState::Idle)
            }

            Command::ClearFault => Err(TransitionError::NotFaulted),

            Command::SetCharge { kw } => {
                if kw > self.max_power_kw {
                    return Err(TransitionError::ExceedsMaxPower {
                        max_kw: self.max_power_kw,
                        requested_kw: kw,
                    });
                }
                if self.last_soc_percent >= FULL_SOC_PERCENT {
                    return Err(TransitionError::CannotChargeWhenFull(self.last_soc_percent));
                }
                if kw == 0 {
                    self.asset_state = AssetState::Idle;
                    return Ok(AssetState::Idle);
                }

                let state = AssetState::Charging { target_kw: kw };
                self.asset_state = state;
                Ok(state)
            }

            Command::SetDischarge { kw } => {
                if kw > self.max_power_kw {
                    return Err(TransitionError::ExceedsMaxPower {
                        max_kw: self.max_power_kw,
                        requested_kw: kw,
                    });
                }

                if self.last_soc_percent <= LOW_SOC_PERCENT {
                    return Err(TransitionError::CannotDischargeWhenEmpty(
                        self.last_soc_percent,
                    ));
                }

                if kw == 0 {
                    self.asset_state = AssetState::Idle;
                    return Ok(AssetState::Idle);
                }

                let state = AssetState::Discharging { target_kw: kw };
                self.asset_state = state;
                Ok(state)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_charge_discharge_stop_lifecycle() {
        let mut battery_controller = BatteryController::new(5000, 70);

        assert_eq!(
            battery_controller.apply_command(Command::SetCharge { kw: 60 }),
            Ok(AssetState::Charging { target_kw: 60 })
        );

        assert_eq!(
            battery_controller.apply_command(Command::SetDischarge { kw: 30 }),
            Ok(AssetState::Discharging { target_kw: 30 })
        );

        assert_eq!(
            battery_controller.apply_command(Command::Stop),
            Ok(AssetState::Idle)
        );
    }

    #[test]
    fn over_temp_fault_lockout_and_clear() {
        let healthy_frame = TelemetryFrame {
            asset_id: 7,
            voltage_mv: 50_000,
            current_ma: 0,
            temp_deci_c: 300,
            soc_percent: 85,
        };

        let fault_cases = [
            (
                TelemetryFrame {
                    temp_deci_c: 500,
                    ..healthy_frame
                },
                FaultReason::Overtemperature { temp_deci_c: 500 },
            ),
            (
                TelemetryFrame {
                    voltage_mv: 20_000,
                    ..healthy_frame
                },
                FaultReason::UnderVoltage { voltage_mv: 20_000 },
            ),
            (
                TelemetryFrame {
                    soc_percent: 5,
                    ..healthy_frame
                },
                FaultReason::CriticalLowSoc { soc_percent: 5 },
            ),
        ];

        for (frame, reason) in fault_cases {
            let mut battery_controller = BatteryController::new(20_000, 70);
            assert_eq!(
                battery_controller.on_telemetry(&frame),
                AssetState::Faulted { reason }
            );
        }

        let mut battery_controller = BatteryController::new(20_000, 70);
        let overtemperature_frame = TelemetryFrame {
            temp_deci_c: 500,
            ..healthy_frame
        };

        battery_controller.on_telemetry(&overtemperature_frame);

        let overtemperature = FaultReason::Overtemperature { temp_deci_c: 500 };
        assert_eq!(
            battery_controller.apply_command(Command::SetCharge { kw: 10 }),
            Err(TransitionError::FaultedLockout(overtemperature))
        );

        assert_eq!(
            battery_controller.apply_command(Command::ClearFault),
            Ok(AssetState::Idle)
        );
    }

    #[test]
    fn auto_stop_at_full_soc_and_reject_further_charging() {
        let mut battery_controller = BatteryController::new(20_000, 99);

        battery_controller
            .apply_command(Command::SetCharge { kw: 10 })
            .unwrap();
        assert_eq!(
            battery_controller.state(),
            AssetState::Charging { target_kw: 10 }
        );

        let frame = TelemetryFrame {
            asset_id: 7,
            voltage_mv: 50_000,
            current_ma: 0,
            temp_deci_c: 300,
            soc_percent: 100,
        };

        battery_controller.on_telemetry(&frame);
        assert_eq!(battery_controller.state(), AssetState::Idle);

        assert_eq!(
            battery_controller.apply_command(Command::SetCharge { kw: 10 }),
            Err(TransitionError::CannotChargeWhenFull(100))
        );

        assert_eq!(battery_controller.state(), AssetState::Idle);
    }
}
