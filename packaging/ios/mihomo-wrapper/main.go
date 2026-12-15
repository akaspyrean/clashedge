// Command mihomo-ios exports the shared Mihomo Go core through the C ABI the
// PacketTunnel Network Extension links against.
//
// iOS forbids spawning an external mihomo process, so the core is compiled
// into the extension as a static archive. The lifecycle implementation
// (start/stop/mode/selection/group snapshot) lives exactly once in
// packaging/android/mihomo-wrapper; this package only converts it to C
// symbols, keeping one Mihomo core for every platform.
package main

/*
#include <stdlib.h>
*/
import "C"

import (
	"unsafe"

	mihomo "github.com/akaspyrean/clashedge/packaging/android/mihomo-wrapper"
)

// clashedge_mihomo_start starts Mihomo from a full runtime YAML config.
// tunFD is the utun socket descriptor owned by the PacketTunnel extension and
// homeDir is a writable directory for geodata/cache.
// Returns NULL on success or an allocated error message that must be released
// with clashedge_mihomo_free_string.
//
//export clashedge_mihomo_start
func clashedge_mihomo_start(configYAML *C.char, tunFD C.int, homeDir *C.char) *C.char {
	return toC(mihomo.Start(C.GoString(configYAML), int(tunFD), C.GoString(homeDir)))
}

//export clashedge_mihomo_stop
func clashedge_mihomo_stop() *C.char {
	return toC(mihomo.Stop())
}

//export clashedge_mihomo_is_running
func clashedge_mihomo_is_running() C.int {
	if mihomo.IsRunning() {
		return 1
	}
	return 0
}

//export clashedge_mihomo_version
func clashedge_mihomo_version() *C.char {
	return C.CString(mihomo.GetVersion())
}

//export clashedge_mihomo_free_string
func clashedge_mihomo_free_string(value *C.char) {
	C.free(unsafe.Pointer(value))
}

// toC maps the Go convention (empty string = success) to the C convention
// (NULL = success), so Swift only has to check for nil.
func toC(message string) *C.char {
	if message == "" {
		return nil
	}
	return C.CString(message)
}

func main() {}
