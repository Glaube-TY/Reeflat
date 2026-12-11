package lanpeer

import (
	"context"
	"encoding/json"
	"net"
	"net/netip"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var localGroup = net.UDPAddr{IP: net.IPv4(239, 255, 77, 64), Port: 42874}

type Discovery struct {
	wake   chan struct{}
	done   chan struct{}
	cancel context.CancelFunc
}

func StartDiscovery(ctx context.Context, address netip.Addr, publish func(context.Context) (syncpeer.LANPresence, error), receive func(context.Context, syncpeer.LANPresence)) (*Discovery, error) {
	interfaces, err := net.Interfaces()
	if err != nil {
		return nil, err
	}
	var selected *net.Interface
	for _, candidate := range interfaces {
		if candidate.Flags&net.FlagUp == 0 || candidate.Flags&net.FlagMulticast == 0 {
			continue
		}
		addrs, _ := candidate.Addrs()
		for _, value := range addrs {
			prefix, err := netip.ParsePrefix(value.String())
			if err == nil && prefix.Addr().Unmap() == address {
				selected = &candidate
				break
			}
		}
		if selected != nil {
			break
		}
	}
	if selected == nil {
		return nil, ErrUnreachable
	}
	incoming, err := net.ListenMulticastUDP("udp4", selected, &localGroup)
	if err != nil {
		return nil, err
	}
	outgoing, err := net.DialUDP("udp4", &net.UDPAddr{IP: address.AsSlice()}, &localGroup)
	if err != nil {
		incoming.Close()
		return nil, err
	}
	ctx, cancel := context.WithCancel(ctx)
	discovery := &Discovery{wake: make(chan struct{}, 1), done: make(chan struct{}), cancel: cancel}
	go func() {
		defer close(discovery.done)
		defer incoming.Close()
		defer outgoing.Close()
		ticker := time.NewTicker(12 * time.Second)
		defer ticker.Stop()
		received := make(chan struct{})
		stop := context.AfterFunc(ctx, func() { _ = incoming.Close() })
		defer stop()
		go func() {
			defer close(received)
			buffer := make([]byte, 2049)
			for ctx.Err() == nil {
				count, from, err := incoming.ReadFromUDPAddrPort(buffer)
				if err != nil {
					return
				}
				if count > 2048 || !from.Addr().IsPrivate() {
					continue
				}
				var presence syncpeer.LANPresence
				if syncv1.Decode(buffer[:count], &presence) != nil {
					continue
				}
				endpoint, err := presence.Endpoint()
				if err == nil && endpoint.Addr() == from.Addr().Unmap() {
					receive(ctx, presence)
				}
			}
		}()
		for ctx.Err() == nil {
			if presence, err := publish(ctx); err == nil {
				source, _ := json.Marshal(presence)
				_ = outgoing.SetWriteDeadline(time.Now().Add(time.Second))
				_, _ = outgoing.Write(source)
			}
			select {
			case <-ctx.Done():
			case <-ticker.C:
			case <-discovery.wake:
			}
		}
		_ = incoming.Close()
		<-received
	}()
	return discovery, nil
}

func (discovery *Discovery) Wake() {
	select {
	case discovery.wake <- struct{}{}:
	default:
	}
}

func (discovery *Discovery) Close() { discovery.cancel(); <-discovery.done }
