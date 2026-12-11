package platform

import (
	"bytes"
	"context"
	"encoding/binary"
	"github.com/fyne-io/image/ico"
	"golang.org/x/net/html"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	"image/png"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"strings"
	"time"
)

var iconBlocked = []netip.Prefix{netip.MustParsePrefix("100.64.0.0/10"), netip.MustParsePrefix("192.0.0.0/24"), netip.MustParsePrefix("192.0.2.0/24"), netip.MustParsePrefix("198.18.0.0/15"), netip.MustParsePrefix("198.51.100.0/24"), netip.MustParsePrefix("203.0.113.0/24"), netip.MustParsePrefix("240.0.0.0/4"), netip.MustParsePrefix("2001:db8::/32"), netip.MustParsePrefix("64:ff9b::/96"), netip.MustParsePrefix("2002::/16")}

func publicIconIP(ip netip.Addr) bool {
	ip = ip.Unmap()
	if !ip.IsGlobalUnicast() || ip.IsPrivate() || ip.IsLoopback() || ip.IsLinkLocalUnicast() {
		return false
	}
	for _, prefix := range iconBlocked {
		if prefix.Contains(ip) {
			return false
		}
	}
	return true
}
func iconURL(raw string) (*url.URL, error) {
	u, err := url.Parse(raw)
	if err != nil || len(raw) > 8192 || u.User != nil || u.Hostname() == "" || u.Scheme != "https" && u.Scheme != "http" || u.Port() != "" && u.Port() != "80" && u.Port() != "443" {
		return nil, ErrInvalid
	}
	return u, nil
}

// Favicon requests never carry a user's URL path, cookies, credentials or local-network access.
func WebsiteIcon(ctx context.Context, raw string) ([]byte, error) {
	origin, err := iconURL(raw)
	if err != nil {
		return nil, err
	}
	origin.Path = "/"
	origin.RawPath = ""
	origin.RawQuery = ""
	origin.Fragment = ""
	// shortcut: favicon fetches get 750 ms to fit the plugin queue; use async I/O for slow sites.
	ctx, cancel := context.WithTimeout(ctx, 750*time.Millisecond)
	defer cancel()
	transport := &http.Transport{Proxy: nil, DisableKeepAlives: true, MaxResponseHeaderBytes: 16384, TLSHandshakeTimeout: 3 * time.Second, DialContext: func(ctx context.Context, network, address string) (net.Conn, error) {
		host, port, err := net.SplitHostPort(address)
		if err != nil {
			return nil, ErrInvalid
		}
		ips, err := net.DefaultResolver.LookupNetIP(ctx, "ip", host)
		if err != nil || len(ips) == 0 {
			return nil, ErrUnavailable
		}
		for _, ip := range ips {
			if !publicIconIP(ip) {
				return nil, ErrInvalid
			}
		}
		var last error
		for _, ip := range ips {
			connection, err := (&net.Dialer{Timeout: 2 * time.Second}).DialContext(ctx, network, net.JoinHostPort(ip.String(), port))
			if err == nil {
				return connection, nil
			}
			last = err
		}
		return nil, last
	}}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport, CheckRedirect: func(request *http.Request, via []*http.Request) error {
		if len(via) >= 3 {
			return ErrInvalid
		}
		_, err := iconURL(request.URL.String())
		return err
	}}
	get := func(u *url.URL, maximum int) ([]byte, *url.URL, error) {
		request, err := http.NewRequestWithContext(ctx, "GET", u.String(), nil)
		if err != nil {
			return nil, nil, err
		}
		request.Header.Set("User-Agent", "Reeflat/1.0")
		response, err := client.Do(request)
		if err != nil {
			return nil, nil, err
		}
		defer response.Body.Close()
		if response.StatusCode != 200 {
			return nil, nil, ErrUnavailable
		}
		data, err := io.ReadAll(io.LimitReader(response.Body, int64(maximum+1)))
		if err != nil || len(data) > maximum {
			return nil, nil, ErrTooLarge
		}
		return data, response.Request.URL, nil
	}
	candidates := []*url.URL{}
	body, base, err := get(origin, 512*1024)
	if err == nil {
		tokenizer := html.NewTokenizer(bytes.NewReader(body))
		tokenizer.SetMaxBuf(16384)
		for len(candidates) < 4 {
			kind := tokenizer.Next()
			if kind == html.ErrorToken {
				break
			}
			if kind != html.StartTagToken && kind != html.SelfClosingTagToken {
				continue
			}
			token := tokenizer.Token()
			if token.Data != "link" {
				continue
			}
			rel, href := "", ""
			for _, attribute := range token.Attr {
				if attribute.Key == "rel" {
					rel = strings.ToLower(attribute.Val)
				}
				if attribute.Key == "href" {
					href = attribute.Val
				}
			}
			isIcon := false
			for _, part := range strings.Fields(rel) {
				isIcon = isIcon || part == "icon" || part == "apple-touch-icon"
			}
			if !isIcon {
				continue
			}
			reference, e := url.Parse(href)
			if e != nil {
				continue
			}
			candidate := base.ResolveReference(reference)
			if _, e = iconURL(candidate.String()); e == nil {
				candidates = append(candidates, candidate)
			}
		}
	}
	fallback := *origin
	fallback.Path = "/favicon.ico"
	candidates = append(candidates, &fallback)
	for _, candidate := range candidates {
		data, _, err := get(candidate, 128*1024)
		if err != nil {
			continue
		}
		icon, err := NormalizeIcon(data)
		if err == nil {
			return icon, nil
		}
	}
	return nil, nil
}
func NormalizeIcon(data []byte) (normalized []byte, failure error) {
	defer func() {
		if recover() != nil {
			normalized = nil
			failure = ErrInvalid
		}
	}()
	if len(data) < 4 || len(data) > 128*1024 {
		return nil, ErrInvalid
	}
	var source image.Image
	var err error
	if len(data) >= 6 && binary.LittleEndian.Uint16(data) == 0 && binary.LittleEndian.Uint16(data[2:]) == 1 {
		count := int(binary.LittleEndian.Uint16(data[4:]))
		if count < 1 || count > 64 || len(data) < 6+count*16 {
			return nil, ErrInvalid
		}
		best, largest := 0, 0
		for i := 0; i < count; i++ {
			entry := data[6+i*16:]
			size, offset := uint64(binary.LittleEndian.Uint32(entry[8:])), uint64(binary.LittleEndian.Uint32(entry[12:]))
			if size < 40 || offset < uint64(6+count*16) || offset+size > uint64(len(data)) {
				return nil, ErrInvalid
			}
			width := int(entry[0])
			if width == 0 {
				width = 256
			}
			if width > largest {
				best = i
				largest = width
			}
			payload := data[int(offset):int(offset+size)]
			if bytes.HasPrefix(payload, []byte{137, 80, 78, 71, 13, 10, 26, 10}) {
				config, e := png.DecodeConfig(bytes.NewReader(payload))
				if e != nil || config.Width < 1 || config.Height < 1 || config.Width > 256 || config.Height > 256 {
					return nil, ErrInvalid
				}
			} else {
				width, height := int32(binary.LittleEndian.Uint32(payload[4:])), int32(binary.LittleEndian.Uint32(payload[8:]))
				if binary.LittleEndian.Uint32(payload) < 40 || width < 1 || width > 256 || height < 2 || height > 512 {
					return nil, ErrInvalid
				}
			}
		}
		// The codec reads frames sequentially; isolate the checked frame at its actual offset.
		entry := data[6+best*16 : 6+(best+1)*16]
		size, offset := int(binary.LittleEndian.Uint32(entry[8:])), int(binary.LittleEndian.Uint32(entry[12:]))
		single := make([]byte, 22+size)
		copy(single, data[:6])
		binary.LittleEndian.PutUint16(single[4:], 1)
		copy(single[6:], entry)
		binary.LittleEndian.PutUint32(single[18:], 22)
		copy(single[22:], data[offset:offset+size])
		source, err = ico.Decode(bytes.NewReader(single))
	} else {
		config, _, e := image.DecodeConfig(bytes.NewReader(data))
		if e != nil || config.Width < 1 || config.Height < 1 || config.Width > 2048 || config.Height > 2048 {
			return nil, ErrInvalid
		}
		source, _, err = image.Decode(bytes.NewReader(data))
	}
	if err != nil || source == nil {
		return nil, ErrInvalid
	}
	bounds := source.Bounds()
	if bounds.Dx() < 1 || bounds.Dy() < 1 || bounds.Dx() > 2048 || bounds.Dy() > 2048 {
		return nil, ErrInvalid
	}
	for _, requested := range []int{128, 96, 64, 48, 32, 24, 16} {
		size := min(requested, max(bounds.Dx(), bounds.Dy()))
		target := image.NewNRGBA(image.Rect(0, 0, size, size))
		width, height := size, size
		if bounds.Dx() > bounds.Dy() {
			height = max(1, size*bounds.Dy()/bounds.Dx())
		} else {
			width = max(1, size*bounds.Dx()/bounds.Dy())
		}
		left, top := (size-width)/2, (size-height)/2
		for y := 0; y < height; y++ {
			for x := 0; x < width; x++ {
				target.Set(left+x, top+y, source.At(bounds.Min.X+x*bounds.Dx()/width, bounds.Min.Y+y*bounds.Dy()/height))
			}
		}
		var output bytes.Buffer
		if (&png.Encoder{CompressionLevel: png.BestCompression}).Encode(&output, target) == nil && output.Len() <= MaxResourceIconBytes {
			return output.Bytes(), nil
		}
	}
	return nil, ErrTooLarge
}
