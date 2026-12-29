/* Drives the simulated device through the public header alone. */
#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "tonewood.h"

#define CHECK(condition)                                        \
    do {                                                        \
        if (!(condition)) {                                     \
            fprintf(stderr, "line %d: %s\n", __LINE__, #condition); \
            return 1;                                           \
        }                                                       \
    } while (0)

static void nap(void) {
    struct timespec ms = {0, 1000000};
    nanosleep(&ms, NULL);
}

/* The next event of `kind` (and request, unless 0), within about 10 s. */
static int wait_for(TonewoodBridge *bridge, uint32_t kind, uint64_t request,
                    TonewoodEvent *event) {
    for (int i = 0; i < 10000; i++) {
        while (tonewood_poll_event(bridge, event) == 1) {
            if (event->kind == kind && (request == 0 || event->request_id == request))
                return 1;
        }
        nap();
    }
    return 0;
}

static int done(TonewoodBridge *bridge, uint64_t request) {
    TonewoodEvent event;
    CHECK(request != 0);
    CHECK(wait_for(bridge, TONEWOOD_EVENT_RESULT, request, &event));
    if (event.code != TONEWOOD_CODE_OK)
        fprintf(stderr, "code %d: %s\n", event.code, event.text);
    CHECK(event.code == TONEWOOD_CODE_OK);
    return 0;
}

int main(void) {
    TonewoodEvent event;
    TonewoodStatus status;
    TonewoodSnapshot snapshot;
    TonewoodDevice device;

    CHECK(tonewood_abi_version() == TONEWOOD_ABI_VERSION);
    TonewoodBridge *bridge = tonewood_bridge_create(TONEWOOD_CREATE_SIMULATED);
    CHECK(bridge != NULL);
    CHECK(wait_for(bridge, TONEWOOD_EVENT_DEVICES_CHANGED, 0, &event));
    CHECK(tonewood_snapshot(bridge, &snapshot) == TONEWOOD_OK);
    CHECK(snapshot.device_count >= 1);
    CHECK(tonewood_device_at(bridge, snapshot.generation, snapshot.device_count - 1,
                             &device) == TONEWOOD_OK);
    CHECK(strcmp(device.uid, TONEWOOD_SIMULATED_UID) == 0 && device.simulated == 1);

    uint32_t inputs[2] = {0, 1};
    CHECK(done(bridge, tonewood_open_device(bridge, device.uid, 48000, 128, inputs, 2)) == 0);
    CHECK(done(bridge, tonewood_play(bridge)) == 0);
    int moved = 0;
    for (int i = 0; i < 10000 && !moved; i++) {
        CHECK(tonewood_status(bridge, &status) == TONEWOOD_OK);
        moved = status.playing && status.transport_frame > 0;
        nap();
    }
    CHECK(moved);
    CHECK(status.state == TONEWOOD_STATE_OPEN && status.simulated == 1);
    CHECK(status.sample_rate_hz == 48000 && status.buffer_frames == 128);
    CHECK(status.transport_host_ns <= tonewood_host_time_ns() + 1000000000u);
    CHECK(done(bridge, tonewood_stop(bridge)) == 0);
    CHECK(done(bridge, tonewood_close_device(bridge)) == 0);
    CHECK(tonewood_bridge_destroy(bridge) == TONEWOOD_OK);
    puts("ok");
    return 0;
}
