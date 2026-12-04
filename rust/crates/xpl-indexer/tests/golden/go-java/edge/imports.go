// Package edge has every kind of import.
package edge

import "C"
import _ "embed"
import . "math"
import alias "encoding/json"

import (
	"database/sql"
	_ "net/http/pprof"
	. "strings"
	yaml "gopkg.in/yaml.v3"
	"gopkg.in/yaml.v2"
	"github.com/go-redis/redis/v9"
	"example.com/x/api/v1"
	"example.com/mypkg-go"
	"example.com/go-"
	"example.com/x/v2"
	"v3"
	"example.com/ünï/çode"
	"example.com/x/..."
	``
	""
	`raw/path`
	m "math/rand/v2"
)

func useImports() {
	_ = Sqrt(Pi)
	_ = alias.Marshal
	var db *sql.DB
	_ = db.Ping()
	_ = ToUpper("x")
	_ = yaml.Marshal
	_ = redis.NewClient
	_ = v9.Nil
	_ = v1.X
	_ = mypkg.Y
	_ = çode.Z
	_ = m.Int()
	_ = C.int(1)
	var s sql.NullString
	s.Valid = true
	sql.Register("x", nil)
}
