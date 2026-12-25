use protocol::TelemetryFrame;
use protocol::devices::RawRegisterBlock;
use std::mem::MaybeUninit;
use std::ptr::NonNull;

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("Failed to allocate sensor hal driver")]
    AllocationFailed,
    #[error("Sensor HAL pointer is NULL")]
    NullPointer,
    #[error("Sensor HAL is Disconnected")]
    Disconnected,
    #[error("Target kilowatt is out of range")]
    OutOfRange,
    #[error("Invalid Telemetry {0}")]
    InvalidTelemetry(#[from] protocol::ParseError),
}

mod ffi {
    #![allow(
        non_upper_case_globals,
        non_camel_case_types,
        non_snake_case,
        dead_code
    )]
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

#[derive(Debug)]
pub struct HardwareDriver {
    handle: NonNull<ffi::SensorHal>,
}

impl HardwareDriver {
    pub fn new(asset_id: u8, initial_soc: u8) -> Result<Self, DriverError> {
        let handle = unsafe { ffi::sensor_hal_create(asset_id, initial_soc) };

        let handle = NonNull::new(handle).ok_or(DriverError::AllocationFailed)?;
        Ok(Self { handle })
    }

    pub fn read_telemetry(&mut self) -> Result<TelemetryFrame, DriverError> {
        let mut out_reg = MaybeUninit::<ffi::HalRegisterBlock>::uninit();
        match unsafe { ffi::sensor_hal_read_registers(self.handle.as_ptr(), out_reg.as_mut_ptr()) }
        {
            ffi::HalStatus::HAL_OK => {
                // The C function writes the complete block when it returns HAL_OK.
                let out_reg = unsafe { out_reg.assume_init() };
                let raw = RawRegisterBlock {
                    asset_id: out_reg.asset_id,
                    status_flags: out_reg.status_flags,
                    voltage_mv: out_reg.voltage_mv,
                    current_ma: out_reg.current_ma,
                    temp_deci_c: out_reg.temp_deci_c,
                    soc_percent: out_reg.soc_percent,
                };
                Ok(TelemetryFrame::try_from(raw)?)
            }
            ffi::HalStatus::HAL_ERR_NULL_PTR => Err(DriverError::NullPointer),
            ffi::HalStatus::HAL_ERR_DISCONNECTED => Err(DriverError::Disconnected),
            ffi::HalStatus::HAL_ERR_OUT_OF_RANGE => Err(DriverError::OutOfRange),
        }
    }

    pub fn set_target_kw(&mut self, target_kw: i32) -> Result<(), DriverError> {
        match unsafe { ffi::sensor_hal_set_target_kw(self.handle.as_ptr(), target_kw) } {
            ffi::HalStatus::HAL_OK => Ok(()),
            ffi::HalStatus::HAL_ERR_NULL_PTR => Err(DriverError::NullPointer),
            ffi::HalStatus::HAL_ERR_DISCONNECTED => Err(DriverError::Disconnected),
            ffi::HalStatus::HAL_ERR_OUT_OF_RANGE => Err(DriverError::OutOfRange),
        }
    }

    pub fn set_connected(&mut self, connected: bool) -> Result<(), DriverError> {
        match unsafe { ffi::sensor_hal_set_connected(self.handle.as_ptr(), connected) } {
            ffi::HalStatus::HAL_OK => Ok(()),
            ffi::HalStatus::HAL_ERR_NULL_PTR => Err(DriverError::NullPointer),
            _ => unreachable!("Unexpected status from HAL Driver"),
        }
    }
}

impl Drop for HardwareDriver {
    fn drop(&mut self) {
        unsafe { ffi::sensor_hal_destroy(self.handle.as_ptr()) }
    }
}

unsafe impl Send for HardwareDriver {}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::{DriverError, HardwareDriver};

    #[test]
    fn reads_initial_telemetry() {
        let mut driver = HardwareDriver::new(7, 42).expect("driver creation should succeed");

        let telemetry = driver
            .read_telemetry()
            .expect("connected driver should return telemetry");

        assert_eq!(telemetry.asset_id, 7);
        assert_eq!(telemetry.voltage_mv, 48_001);
        assert_eq!(telemetry.current_ma, 0);
        assert_eq!(telemetry.soc_percent, 42);
    }

    #[test]
    fn target_kw_updates_telemetry() {
        let mut driver = HardwareDriver::new(1, 50).expect("driver creation should succeed");

        driver
            .set_target_kw(10)
            .expect("valid target should succeed");
        let telemetry = driver
            .read_telemetry()
            .expect("connected driver should return telemetry");

        assert_eq!(telemetry.current_ma, 2_000);
        assert_eq!(telemetry.temp_deci_c, 245);
    }

    #[test]
    fn target_kw_out_of_range_is_reported() {
        let mut driver = HardwareDriver::new(1, 50).expect("driver creation should succeed");

        assert!(matches!(
            driver.set_target_kw(151),
            Err(DriverError::OutOfRange)
        ));
    }

    #[test]
    fn minimum_integer_target_is_out_of_range() {
        let mut driver = HardwareDriver::new(1, 50).expect("driver creation should succeed");

        assert!(matches!(
            driver.set_target_kw(i32::MIN),
            Err(DriverError::OutOfRange)
        ));
    }

    #[test]
    fn disconnected_driver_returns_error_and_can_reconnect() {
        let mut driver = HardwareDriver::new(1, 50).expect("driver creation should succeed");

        driver
            .set_connected(false)
            .expect("disconnecting should succeed");
        assert!(matches!(
            driver.read_telemetry(),
            Err(DriverError::Disconnected)
        ));

        driver
            .set_connected(true)
            .expect("reconnecting should succeed");
        assert!(driver.read_telemetry().is_ok());
    }
}
