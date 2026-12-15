module github.com/akaspyrean/clashedge/packaging/ios/mihomo-wrapper

go 1.26.0

require (
	github.com/akaspyrean/clashedge/packaging/android/mihomo-wrapper v0.0.0
	github.com/metacubex/mihomo v1.19.33
)

// The lifecycle implementation is shared with Android; this module only adds
// the C ABI the iOS PacketTunnel extension links against.
replace github.com/akaspyrean/clashedge/packaging/android/mihomo-wrapper => ../../android/mihomo-wrapper

// CI checks out mihomo next to the repository (same convention as the Android
// wrapper build) or points MIHOMO_SOURCE at it; `go mod tidy` needs the source.
replace github.com/metacubex/mihomo => ../../../../mihomo-source
