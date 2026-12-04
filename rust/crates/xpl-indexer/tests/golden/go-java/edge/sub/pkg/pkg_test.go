package pkg_test

import (
	"testing"

	"example.com/edge/sub/pkg"
)

func TestRun(t *testing.T) { pkg.Run(&pkg.Service{}) }
