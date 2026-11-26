#include <cstdint>
#include "motor_synergy.h"

#include <cstddef>
#include <memory>
#include <type_traits>

extern "C" {

struct sd_point {
    double x, y, t;
};

struct sd_config {
    double fitts_a;
    double fitts_b;
    double target_width;
    double undershoot_min;
    double undershoot_max;
    double peak_time_ratio;
    double primary_sigma_min;
    double primary_sigma_max;
    double overshoot_prob;
    double overshoot_min;
    double overshoot_max;
    double correction_sigma_min;
    double correction_sigma_max;
    double second_correction_prob;
    double curvature_scale;
    double ou_theta;
    double ou_sigma;
    double tremor_freq_min;
    double tremor_freq_max;
    double tremor_amp_min;
    double tremor_amp_max;
    double sdn_k;
    double sample_dt_mean;
    double gamma_shape;
};

struct sd_metrics {
    double movement_time;
    double path_length;
    double straight_distance;
    double path_efficiency;
    double peak_speed;
    double time_to_peak;
    std::int32_t num_submovements;
    double endpoint_error;
    double fitts_predicted_mt;
};

} // extern "C"

static_assert(sizeof(sd_point) == sizeof(motor_synergy::trajectory_point));
static_assert(alignof(sd_point) == alignof(motor_synergy::trajectory_point));
static_assert(std::is_standard_layout_v<sd_point>);
static_assert(std::is_standard_layout_v<sd_config>);
static_assert(std::is_standard_layout_v<sd_metrics>);
static_assert(sizeof(int) == sizeof(std::int32_t));

namespace {

// Copy fields instead of aliasing unrelated C++ struct types.
std::size_t copy_path(const std::vector<motor_synergy::trajectory_point>& path,
                      sd_point** out) {
    auto buffer = std::make_unique<sd_point[]>(path.size());
    for (std::size_t i = 0; i < path.size(); ++i) {
        buffer[i] = {path[i].x, path[i].y, path[i].t};
    }
    *out = buffer.release();
    return path.size();
}

} // namespace

extern "C" {

void sd_default_config(sd_config* out) noexcept {
    try {
        if (!out) return;
        const motor_synergy::config c{};
        *out = {
            c.fitts_a, c.fitts_b, c.target_width,
            c.undershoot_min, c.undershoot_max, c.peak_time_ratio,
            c.primary_sigma_min, c.primary_sigma_max,
            c.overshoot_prob, c.overshoot_min, c.overshoot_max,
            c.correction_sigma_min, c.correction_sigma_max,
            c.second_correction_prob, c.curvature_scale, c.ou_theta, c.ou_sigma,
            c.tremor_freq_min, c.tremor_freq_max, c.tremor_amp_min, c.tremor_amp_max,
            c.sdn_k, c.sample_dt_mean, c.gamma_shape
        };
    } catch (...) {
        // Constructing and copying the numeric defaults cannot throw.
    }
}

std::size_t sd_generate(double x0, double y0, double x1, double y1,
                        const sd_config* c, std::uint64_t seed,
                        sd_point** out) noexcept {
    try {
        if (!out) return 0;
        *out = nullptr;
        if (!c || seed == 0) return 0;
        const motor_synergy::config config{
            c->fitts_a, c->fitts_b, c->target_width,
            c->undershoot_min, c->undershoot_max, c->peak_time_ratio,
            c->primary_sigma_min, c->primary_sigma_max,
            c->overshoot_prob, c->overshoot_min, c->overshoot_max,
            c->correction_sigma_min, c->correction_sigma_max,
            c->second_correction_prob, c->curvature_scale, c->ou_theta, c->ou_sigma,
            c->tremor_freq_min, c->tremor_freq_max, c->tremor_amp_min, c->tremor_amp_max,
            c->sdn_k, c->sample_dt_mean, c->gamma_shape
        };
        return copy_path(motor_synergy::generate(x0, y0, x1, y1, config, seed), out);
    } catch (...) {
        if (out) *out = nullptr;
        return 0;
    }
}

std::size_t sd_windmouse(double x0, double y0, double x1, double y1,
                         std::uint64_t seed, sd_point** out) noexcept {
    try {
        if (!out) return 0;
        *out = nullptr;
        if (seed == 0) return 0;
        return copy_path(
            windmouse::generate(x0, y0, x1, y1, 9.0, 3.0, 15.0, 8.0, seed), out);
    } catch (...) {
        if (out) *out = nullptr;
        return 0;
    }
}

void sd_free(sd_point* points) noexcept {
    try {
        delete[] points;
    } catch (...) {
        // The buffer contains only trivially destructible numeric values.
    }
}

int sd_compute_metrics(const sd_point* points, std::size_t n,
                       double tx, double ty, double width, double dist,
                       sd_metrics* out) noexcept {
    try {
        if (!out || (n != 0 && !points)) return -1;
        std::vector<motor_synergy::trajectory_point> path;
        path.reserve(n);
        for (std::size_t i = 0; i < n; ++i) {
            path.push_back({points[i].x, points[i].y, points[i].t});
        }
        const auto m = motor_synergy::compute_metrics(path, tx, ty, width, dist);
        *out = {
            m.movement_time, m.path_length, m.straight_distance,
            m.path_efficiency, m.peak_speed, m.time_to_peak,
            m.num_submovements, m.endpoint_error, m.fitts_predicted_mt
        };
        return 0;
    } catch (...) {
        return -1;
    }
}

} // extern "C"
