#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

    typedef struct SensorHal SensorHal;

    // Matches protocol::devices::RegisterBlock data
    typedef struct {
        uint8_t  asset_id;
        uint8_t  status_flags;
        uint16_t voltage_mv;
        int16_t  current_ma;
        int16_t  temp_deci_c;
        uint8_t  soc_percent;
    } HalRegisterBlock;
    
    typedef enum {
        HAL_OK = 0,
        HAL_ERR_NULL_PTR = -1,
        HAL_ERR_DISCONNECTED = -2,
        HAL_ERR_OUT_OF_RANGE = -3
    } HalStatus;

    SensorHal *sensor_hal_create(uint8_t asset_id, uint8_t initial_soc);
    void sensor_hal_destroy(SensorHal *handle);

    HalStatus sensor_hal_read_registers(SensorHal *handle, HalRegisterBlock *out_reg);
    HalStatus sensor_hal_set_target_kw(SensorHal *handle, int32_t target_kw);
    HalStatus sensor_hal_set_connected(SensorHal *handle, bool connected);

#ifdef __cplusplus
}
#endif