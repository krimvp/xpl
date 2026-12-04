// the root module
module "example.com/edge" // quoted

go 1.22

require (
	example.com/other v1.2.3
	gopkg.in/yaml.v3 v3.0.1
)

replace example.com/other => ./other

replace (
	example.com/gone v1.0.0 => example.com/elsewhere v1.0.1
	`example.com/sub` => "./sub"
	example.com/up => ../outside
)
