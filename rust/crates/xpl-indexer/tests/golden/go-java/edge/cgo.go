//go:build cgo && (linux || darwin)
// +build cgo
// +build linux darwin

package edge

/*
#include <stdio.h>
#include <stdlib.h>

static void hello(const char* s) { printf("%s\n", s); }
*/
import "C"

import "unsafe"

//export GoCallback
func GoCallback(n C.int) C.int {
	return n + 1
}

func CallC(msg string) {
	cs := C.CString(msg)
	defer C.free(unsafe.Pointer(cs))
	C.hello(cs)
	var size C.size_t = C.size_t(len(msg))
	_ = size
	_ = C.GoString(cs)
	_ = (*C.char)(unsafe.Pointer(cs))
}
