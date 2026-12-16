package mihomo

import (
	"sync"

	"github.com/metacubex/mihomo/config"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/hub"
	"github.com/metacubex/mihomo/hub/executor"
	"github.com/metacubex/mihomo/log"
)

var (
	coreMu  sync.Mutex
	started bool
)

func Start(configYAML string, tunFD int, homeDir string) string {
	coreMu.Lock()
	defer coreMu.Unlock()

	if started {
		return "already started"
	}

	if homeDir != "" {
		C.SetHomeDir(homeDir)
	}

	options := []hub.Option{}
	if tunFD > 0 {
		options = append(options, func(cfg *config.Config) {
			cfg.General.Tun.FileDescriptor = tunFD
		})
	}

	log.SetLevel(log.INFO)

	if err := hub.Parse([]byte(configYAML), options...); err != nil {
		return "parse: " + err.Error()
	}

	started = true
	return ""
}

func Stop() string {
	coreMu.Lock()
	defer coreMu.Unlock()

	if !started {
		return "not running"
	}

	executor.Shutdown()
	started = false
	return ""
}

func GetVersion() string {
	return C.Version
}

func IsRunning() bool {
	coreMu.Lock()
	defer coreMu.Unlock()
	return started
}
