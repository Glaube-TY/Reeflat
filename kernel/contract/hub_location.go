package contract

import (
	"errors"
	"net"
	"net/url"
	"regexp"
	"strconv"
	"strings"
)

type HubLocation struct {
	Address   string `json:"address"`
	Identity  string `json:"identity"`
	ServerKey string `json:"serverKey,omitempty"`
}

var hubIdentityPattern = regexp.MustCompile(`^[A-Za-z0-9_-]{8,128}$`)
var hubServerKeyPattern = regexp.MustCompile(`^[a-f0-9]{64}$`)

var serviceDNSLabel = regexp.MustCompile(`^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$`)

func ValidServiceOrigin(address string) bool {
	if len(address) == 0 || len(address) > 512 || strings.ContainsAny(address, "\\?#@%") {
		return false
	}
	origin, err := url.Parse(address)
	if err != nil || origin.Scheme != "https" || origin.Host == "" || origin.User != nil || origin.Opaque != "" || address != "https://"+origin.Host || strings.HasSuffix(origin.Host, ":") {
		return false
	}
	host := strings.TrimSuffix(origin.Hostname(), ".")
	if host == "" || strings.EqualFold(host, "localhost") || strings.HasSuffix(strings.ToLower(host), ".localhost") {
		return false
	}
	if port := origin.Port(); port != "" {
		number, err := strconv.Atoi(port)
		if err != nil || number < 1 || number > 65535 || number == 443 || strconv.Itoa(number) != port {
			return false
		}
	}
	if ip := net.ParseIP(host); ip != nil {
		if addressIPv4 := ip.To4(); addressIPv4 != nil && (addressIPv4[0] == 0 || origin.Hostname() != addressIPv4.String()) {
			return false
		}
		return !ip.IsLoopback() && !ip.IsUnspecified() && !ip.IsLinkLocalUnicast() && !ip.IsMulticast()
	}
	for _, label := range strings.Split(host, ".") {
		if !serviceDNSLabel.MatchString(label) {
			return false
		}
	}
	return true
}

func (p HubLocation) Validate() error {
	if len(p.Address) > 2048 || len(p.Identity) > 128 || !hubIdentityPattern.MatchString(p.Identity) {
		return errors.New("invalid_argument")
	}
	u, err := url.Parse(p.Address)
	if err != nil || u.Host == "" || u.User != nil || u.RawQuery != "" || u.ForceQuery || u.Fragment != "" || u.RawFragment != "" || u.Opaque != "" || u.String() != p.Address || strings.ContainsAny(p.Address, `\ `) || strings.IndexFunc(p.Address, func(r rune) bool { return r < 33 || r == 127 }) >= 0 {
		return errors.New("invalid_argument")
	}
	if p.ServerKey != "" && (u.Scheme != "https" || !hubServerKeyPattern.MatchString(p.ServerKey)) {
		return errors.New("invalid_argument")
	}
	if u.Scheme != "https" {
		// Allow http only for local test / loopback
		if u.Scheme != "http" {
			return errors.New("invalid_argument")
		}
		host := u.Hostname()
		if host != "127.0.0.1" && host != "localhost" && host != "::1" {
			return errors.New("invalid_argument")
		}
	}
	if u.Hostname() == "" || strings.HasSuffix(u.Host, ":") {
		return errors.New("invalid_argument")
	}
	if port := u.Port(); port != "" {
		if _, err := net.LookupPort("tcp", port); err != nil {
			return errors.New("invalid_argument")
		}
	}
	return nil
}

func (p HubLocation) ValidateAdvertisement() error {
	if err := p.Validate(); err != nil {
		return err
	}
	address, _ := url.Parse(p.Address)
	host := strings.ToLower(strings.TrimSuffix(address.Hostname(), "."))
	ip := net.ParseIP(host)
	if address.Scheme != "https" || address.EscapedPath() != "" && address.EscapedPath() != "/" ||
		host == "localhost" || strings.HasSuffix(host, ".localhost") ||
		ip != nil && (ip.IsLoopback() || ip.IsUnspecified() || ip.IsLinkLocalUnicast() || ip.IsMulticast()) {
		return errors.New("invalid_argument")
	}
	return nil
}

func (p HubLocation) MatchesConnection(candidate HubLocation) bool {
	return p.Address == candidate.Address && p.Identity == candidate.Identity &&
		(p.ServerKey == "" || p.ServerKey == candidate.ServerKey)
}
