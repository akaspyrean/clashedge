package main

import "C"

import (
	"unsafe"

	mihomo "github.com/akaspyrean/clashedge/packaging/android/mihomo-wrapper"
)

func clashedge_mihomo_start(configYAML *C.char, tunFD C.int, homeDir *C.char) *C.char {
	return toC(mihomo.Start(C.GoString(configYAML), int(tunFD), C.GoString(homeDir)))
}

func clashedge_mihomo_stop() *C.char {
	return toC(mihomo.Stop())
}

func clashedge_mihomo_is_running() C.int {
	if mihomo.IsRunning() {
		return 1
	}
	return 0
}

func clashedge_mihomo_version() *C.char {
	return C.CString(mihomo.GetVersion())
}

func clashedge_mihomo_free_string(value *C.char) {
	C.free(unsafe.Pointer(value))
}

func toC(message string) *C.char {
	if message == "" {
		return nil
	}
	return C.CString(message)
}

func main() {}
