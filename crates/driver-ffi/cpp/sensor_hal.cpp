#include "sensor_hal.hpp"

#include <algorithm>

struct SensorHal {
    uint8_t asset_id;
    uint8_t soc_percent;
    int32_t target_kw{0};
    bool connected{true};
    uint32_t poll_count{0};

    SensorHal(uint8_t id, uint8_t initial_soc)
        : asset_id(id), soc_percent(std::min<uint8_t>(initial_soc, 100)) {}
};

extern "C" {

    SensorHal *sensor_hal_create(uint8_t asset_id, uint8_t initial_soc) {
        return new (std::nothrow) SensorHal(asset_id, initial_soc);
    }

    void sensor_hal_destroy(SensorHal *handle) {
        delete handle;
    }

    HalStatus sensor_hal_read_registers(SensorHal *handle, HalRegisterBlock *out_reg) {
        if (!handle || !out_reg) {
            return HAL_ERR_NULL_PTR;
        }

        if (!handle->connected) {
            return HAL_ERR_DISCONNECTED;
        }

        try {
            handle->poll_count++;

            constexpr uint16_t base_voltage = 48'000;
            const int16_t current = static_cast<int16_t>(std::clamp(handle->target_kw * 200, -30'000, 30'000));
            const int16_t temp = static_cast<int16_t>(240 + std::abs(handle->target_kw) / 2);

            *out_reg = HalRegisterBlock{
                .asset_id = handle->asset_id,
                .status_flags = 0x01,
                .voltage_mv = static_cast<uint16_t>(base_voltage + (handle->poll_count % 50)),
                .current_ma = current,
                .temp_deci_c = temp,
                .soc_percent = handle->soc_percent,
            };
            return HAL_OK;
        }
        catch (...)
        {
            return HAL_ERR_OUT_OF_RANGE;
        }
    }

    HalStatus sensor_hal_set_target_kw(SensorHal *handle, int32_t target_kw) {
        if (!handle) {
            return HAL_ERR_NULL_PTR;
        }
        if (!handle->connected) {
            return HAL_ERR_DISCONNECTED;
        }
        if (target_kw < -150 || target_kw > 150) {
            return HAL_ERR_OUT_OF_RANGE;
        }

        handle->target_kw = target_kw;
        return HAL_OK;
    }

    HalStatus sensor_hal_set_connected(SensorHal *handle, bool connected) {
        if (!handle) {
            return HAL_ERR_NULL_PTR;
        }

        handle->connected = connected;
        return HAL_OK;
    }
}

