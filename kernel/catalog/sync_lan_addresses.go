package catalog

import (
	"net"
	"net/netip"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func lanAddresses() ([]string, error) {
	interfaces, err := net.Interfaces()
	if err != nil {
		return nil, err
	}
	result := []string{}
	for _, entry := range interfaces {
		if entry.Flags&net.FlagUp == 0 {
			continue
		}
		addresses, err := entry.Addrs()
		if err != nil {
			return nil, err
		}
		for _, value := range addresses {
			prefix, err := netip.ParsePrefix(value.String())
			if err != nil {
				continue
			}
			ip := prefix.Addr().Unmap()
			if !ip.IsLoopback() && !ip.IsPrivate() && !ip.IsLinkLocalUnicast() {
				continue
			}
			if ip.Is6() && ip.IsLinkLocalUnicast() {
				ip = ip.WithZone(entry.Name)
			}
			result = append(result, ip.String())
			if len(result) > 128 {
				return nil, storage.ErrBodyTooLarge
			}
		}
	}
	slices.Sort(result)
	result = slices.Compact(result)
	// Prefer the current multicast route without sending a packet.
	if route, err := net.DialUDP("udp4", nil, &net.UDPAddr{IP: net.IPv4(224, 0, 0, 251), Port: 5353}); err == nil {
		preferred := route.LocalAddr().(*net.UDPAddr).IP.String()
		route.Close()
		if index := slices.Index(result, preferred); index > 0 {
			copy(result[1:index+1], result[:index])
			result[0] = preferred
		}
	}
	return result, nil
}
