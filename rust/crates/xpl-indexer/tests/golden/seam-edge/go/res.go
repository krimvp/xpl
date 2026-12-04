package main

import (
	"os"
	"path/filepath"
)

func load() {
	os.ReadFile("go/data.json")
	os.ReadFile(filepath.Join("go", "store", "missing.json"))
	filepath.Glob("go/*.json")
	filepath.Glob(`go/store/*_windows.go`)
}
