package main

/*
#include <stdlib.h>
*/
import "C"

import (
	"unsafe"

	mihomo "github.com/akaspyrean/clashedge/packaging/android/mihomo-wrapper"
)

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

func toC(message string) *C.char {
	if message == "" {
		return nil
	}
	return C.CString(message)
}

func main() {}
