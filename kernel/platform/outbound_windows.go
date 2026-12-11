package platform

import (
	"context"
	"crypto/sha256"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"path"
	"strings"
	"unsafe"

	"golang.org/x/sys/windows"
)

var winHTTP = windows.NewLazySystemDLL("winhttp.dll")
var winProxyConfig = winHTTP.NewProc("WinHttpGetIEProxyConfigForCurrentUser")
var winProxyForURL = winHTTP.NewProc("WinHttpGetProxyForUrl")
var winOpen = winHTTP.NewProc("WinHttpOpen")
var winClose = winHTTP.NewProc("WinHttpCloseHandle")
var winTimeouts = winHTTP.NewProc("WinHttpSetTimeouts")
var proxyJobs = make(chan struct{}, 4)
var freeGlobal = windows.NewLazySystemDLL("kernel32.dll").NewProc("GlobalFree")

type windowsProxySettings struct {
	autoDetect int32
	pac        *uint16
	proxy      *uint16
	bypass     *uint16
}

type windowsPACOptions struct {
	flags          uint32
	discovery      uint32
	script         *uint16
	reserved       uintptr
	reservedNumber uint32
	autoLogin      int32
}

type windowsProxyResult struct {
	access uint32
	proxy  *uint16
	bypass *uint16
}

func init() {
	nativeNetworkProxy = NetworkProxy{Resolve: resolveWindowsProxy, Generation: windowsProxyGeneration}
}

func windowsString(pointer *uint16) string {
	if pointer == nil {
		return ""
	}
	return windows.UTF16PtrToString(pointer)
}

func freeWindowsString(pointer *uint16) {
	if pointer != nil {
		freeGlobal.Call(uintptr(unsafe.Pointer(pointer)))
	}
}

func readWindowsProxy() windowsProxySettings {
	var settings windowsProxySettings
	winProxyConfig.Call(uintptr(unsafe.Pointer(&settings)))
	return settings
}

func (settings windowsProxySettings) close() {
	freeWindowsString(settings.pac)
	freeWindowsString(settings.proxy)
	freeWindowsString(settings.bypass)
}

func windowsProxyGeneration() string {
	settings := readWindowsProxy()
	defer settings.close()
	addresses, _ := net.InterfaceAddrs()
	return fmt.Sprintf("%x", sha256.Sum256([]byte(fmt.Sprint(settings.autoDetect, windowsString(settings.pac), windowsString(settings.proxy), windowsString(settings.bypass), addresses))))
}

func windowsBypass(host, overrides string) bool {
	host = strings.TrimSuffix(strings.ToLower(host), ".")
	for _, rule := range strings.FieldsFunc(strings.ToLower(overrides), func(value rune) bool { return value == ';' || value == ',' || value == ' ' }) {
		if rule == "<local>" && !strings.Contains(host, ".") || rule == host {
			return true
		}
		if matched, _ := path.Match(rule, host); matched {
			return true
		}
	}
	return false
}

func windowsProxyURL(raw, scheme string) (*url.URL, error) {
	proxyScheme := "http"
	for _, item := range strings.FieldsFunc(raw, func(value rune) bool { return value == ';' || value == ' ' || value == '\t' }) {
		if strings.EqualFold(item, "DIRECT") {
			return nil, nil
		}
		if protocol, address, found := strings.Cut(item, "="); found {
			if !strings.EqualFold(protocol, scheme) {
				continue
			}
			item = address
		}
		switch strings.ToUpper(item) {
		case "PROXY", "HTTP":
			proxyScheme = "http"
			continue
		case "HTTPS":
			proxyScheme = "https"
			continue
		case "SOCKS", "SOCKS5":
			proxyScheme = "socks5"
			continue
		}
		if !strings.Contains(item, "://") {
			item = proxyScheme + "://" + item
		}
		address, err := url.Parse(item)
		if err == nil && address.Hostname() != "" && address.User == nil && address.Path == "" &&
			address.RawQuery == "" && address.Fragment == "" && (address.Scheme == "http" || address.Scheme == "https" || address.Scheme == "socks5") {
			return address, nil
		}
	}
	return nil, nil
}

func resolveWindowsProxy(ctx context.Context, request *url.URL) (*url.URL, error) {
	select {
	case proxyJobs <- struct{}{}:
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	result := make(chan *url.URL, 1)
	go func() {
		defer func() { <-proxyJobs }()
		result <- windowsProxyFor(request)
	}()
	select {
	case selected := <-result:
		return selected, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func windowsProxyFor(request *url.URL) *url.URL {
	settings := readWindowsProxy()
	defer settings.close()
	if windowsBypass(request.Hostname(), windowsString(settings.bypass)) {
		return nil
	}
	if settings.pac != nil || settings.autoDetect != 0 {
		userAgent, _ := windows.UTF16PtrFromString("Reeflat")
		session, _, _ := winOpen.Call(uintptr(unsafe.Pointer(userAgent)), 1, 0, 0, 0)
		if session == 0 {
			proxy, _ := windowsProxyURL(windowsString(settings.proxy), request.Scheme)
			return proxy
		}
		defer winClose.Call(session)
		winTimeouts.Call(session, 900, 900, 900, 900)
		options := windowsPACOptions{script: settings.pac}
		if settings.pac != nil {
			options.flags |= 2
		}
		if settings.autoDetect != 0 {
			options.flags |= 1
			options.discovery = 3
		}
		target := *request
		target.RawQuery, target.Fragment = "", ""
		address, err := windows.UTF16PtrFromString(target.String())
		if err != nil {
			return nil
		}
		var selected windowsProxyResult
		ok, _, _ := winProxyForURL.Call(session, uintptr(unsafe.Pointer(address)), uintptr(unsafe.Pointer(&options)), uintptr(unsafe.Pointer(&selected)))
		defer freeWindowsString(selected.proxy)
		defer freeWindowsString(selected.bypass)
		if ok == 0 {
			proxy, _ := windowsProxyURL(windowsString(settings.proxy), request.Scheme)
			return proxy
		}
		if selected.access == 1 || windowsBypass(request.Hostname(), windowsString(selected.bypass)) {
			return nil
		}
		proxy, _ := windowsProxyURL(windowsString(selected.proxy), request.Scheme)
		return proxy
	}
	if settings.proxy != nil {
		proxy, _ := windowsProxyURL(windowsString(settings.proxy), request.Scheme)
		return proxy
	}
	proxy, _ := http.ProxyFromEnvironment(&http.Request{URL: request})
	return proxy
}
