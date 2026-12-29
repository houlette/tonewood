// Checks that Swift imports the header and can drive the simulated device.
import Foundation
import Tonewood

func check(_ condition: Bool, _ what: String) {
    if !condition {
        FileHandle.standardError.write("failed: \(what)\n".data(using: .utf8)!)
        exit(1)
    }
}

let bridge = tonewood_bridge_create(UInt32(TONEWOOD_CREATE_SIMULATED))
check(bridge != nil, "create")

func result(_ request: UInt64) {
    var event = TonewoodEvent()
    for _ in 0..<10_000 {
        while tonewood_poll_event(bridge, &event) == 1 {
            if event.request_id == request {
                check(event.code == TONEWOOD_CODE_OK, "result of \(request)")
                return
            }
        }
        usleep(1000)
    }
    check(false, "no result for \(request)")
}

result(tonewood_open_device(bridge, TONEWOOD_SIMULATED_UID, 48_000, 128, nil, 0))
result(tonewood_play(bridge))
var status = TonewoodStatus()
check(tonewood_status(bridge, &status) == TONEWOOD_OK, "status")
check(status.state == UInt32(TONEWOOD_STATE_OPEN), "open")
check(tonewood_bridge_destroy(bridge) == TONEWOOD_OK, "destroy")
print("ok")
