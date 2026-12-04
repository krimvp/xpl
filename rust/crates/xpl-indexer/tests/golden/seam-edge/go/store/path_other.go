//go:build !windows

package store

func platformPath() string { return "/" }
