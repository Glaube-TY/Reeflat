package account

import (
	"encoding/json"
	"errors"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrProtocol = errors.New("account_protocol_error")
var ErrAuthentication = errors.New("authentication_required")
var ErrEntitlement = errors.New("entitlement_required")
var ErrUnknown = errors.New("unknown")
var ErrUnavailable = errors.New("capability_unavailable")
var ErrConflict = errors.New("conflict")
var bearerPattern = regexp.MustCompile(`^[A-Za-z0-9._~+/-]+=*$`)

type Profile struct {
	ID    string `json:"accountId"`
	Email string `json:"emailLabel"`
	*Membership
}
type Membership struct {
	Kind      string  `json:"membership"`
	ExpiresAt *string `json:"expiresAt"`
	State     string  `json:"membershipState"`
}
type Status struct {
	SignedIn            bool     `json:"signedIn"`
	Account             *Profile `json:"account"`
	Entitlements        []string `json:"entitlements"`
	RedemptionAvailable bool     `json:"redemptionAvailable"`
}
type Session struct {
	profile                       Profile
	access, refresh               string
	accessExpires, refreshExpires time.Time
	entitlements                  []string
	redemptionAvailable           *bool
}
type accountWire struct {
	Account             Profile  `json:"account"`
	Entitlements        []string `json:"entitlements"`
	RedemptionAvailable *bool    `json:"redemptionAvailable"`
}
type sessionWire struct {
	accountWire
	AccessToken      string `json:"accessToken"`
	AccessExpiresAt  string `json:"accessExpiresAt"`
	RefreshToken     string `json:"refreshToken"`
	RefreshExpiresAt string `json:"refreshExpiresAt"`
}

func (*Session) String() string   { return "AccountSession(<redacted>)" }
func (*Session) GoString() string { return "AccountSession(<redacted>)" }
func (s *Session) Status() Status {
	if s == nil {
		return Status{Entitlements: []string{}}
	}
	profile := s.profile
	return Status{
		SignedIn: true, Account: &profile, Entitlements: slices.Clone(s.entitlements),
		RedemptionAvailable: s.redemptionAvailable != nil && *s.redemptionAvailable,
	}
}
func (s *Session) AccessExpired(now time.Time) bool {
	return s != nil && !s.accessExpires.After(now)
}
func (s *Session) SameCredentials(other *Session) bool {
	return s != nil && other != nil && s.profile.ID == other.profile.ID && s.access == other.access && s.refresh == other.refresh
}
func (s *Session) AccountID() string {
	if s == nil {
		return ""
	}
	return s.profile.ID
}

type storedAccountProfile struct {
	ID    string `json:"id"`
	Email string `json:"email"`
	*Membership
}
type storedSessionWire struct {
	Account             storedAccountProfile `json:"account"`
	Entitlements        []string             `json:"entitlements"`
	RedemptionAvailable *bool                `json:"redemptionAvailable,omitempty"`
	AccessToken         string               `json:"accessToken"`
	AccessExpiresAt     string               `json:"accessExpiresAt"`
	RefreshToken        string               `json:"refreshToken"`
	RefreshExpiresAt    string               `json:"refreshExpiresAt"`
}

// EncodeSecret belongs to the encrypted local envelope, not the account HTTP contract.
func (s *Session) EncodeSecret() ([]byte, error) {
	if s == nil {
		return []byte("null"), nil
	}
	wire := storedSessionWire{
		Account:      storedAccountProfile{s.profile.ID, s.profile.Email, s.profile.Membership},
		Entitlements: slices.Clone(s.entitlements), RedemptionAvailable: s.redemptionAvailable,
		AccessToken: s.access, AccessExpiresAt: s.accessExpires.UTC().Format(time.RFC3339Nano),
		RefreshToken: s.refresh, RefreshExpiresAt: s.refreshExpires.UTC().Format(time.RFC3339Nano),
	}
	source, err := json.Marshal(wire)
	if err != nil || len(source) > 32768 {
		return nil, ErrProtocol
	}
	if _, err := DecodeStoredSession(source); err != nil {
		return nil, err
	}
	return source, nil
}

// DecodeStoredSession accepts only authenticated, locally protected session bytes.
func DecodeStoredSession(source []byte) (*Session, error) {
	var fields map[string]json.RawMessage
	var wire storedSessionWire
	if len(source) > 32768 || contract.Decode(source, &fields) != nil {
		return nil, ErrProtocol
	}
	required := []string{"account", "entitlements", "accessToken", "accessExpiresAt", "refreshToken", "refreshExpiresAt"}
	profileKeys := []string{"id", "email"}
	if flag, ok := fields["redemptionAvailable"]; ok {
		if !displayBool(flag) {
			return nil, ErrProtocol
		}
		required = append(required, "redemptionAvailable")
		profileKeys = append(profileKeys, "membership", "expiresAt", "membershipState")
	}
	if exactObject(source, required, &wire) != nil ||
		exactObject(fields["account"], profileKeys, &wire.Account) != nil ||
		!validAccountText(wire.Account.ID, 128) ||
		wire.Account.Email != "" && !validAccountText(wire.Account.Email, 320) ||
		wire.RedemptionAvailable != nil && !validMembership(wire.Account.Membership) ||
		!validBearer(wire.AccessToken) || !validBearer(wire.RefreshToken) {
		return nil, ErrProtocol
	}
	entitlements, err := validEntitlements(wire.Entitlements)
	access, accessErr := parseAccountTime(wire.AccessExpiresAt)
	refresh, refreshErr := parseAccountTime(wire.RefreshExpiresAt)
	if err != nil || accessErr != nil || refreshErr != nil {
		return nil, ErrProtocol
	}
	label := ""
	if at := strings.LastIndexByte(wire.Account.Email, '@'); at >= 0 {
		label = "•••" + wire.Account.Email[at:]
	}
	return &Session{
		profile: Profile{ID: wire.Account.ID, Email: label, Membership: wire.Account.Membership},
		access:  wire.AccessToken, refresh: wire.RefreshToken, accessExpires: access, refreshExpires: refresh,
		entitlements: entitlements, redemptionAvailable: wire.RedemptionAvailable,
	}, nil
}

func (s *Session) MarshalJSON() ([]byte, error) { return json.Marshal(s.Status()) }
func DecodeSession(source []byte) (*Session, error) {
	if len(source) > 32768 {
		return nil, ErrProtocol
	}
	var wire sessionWire
	if decodeAccountPayload(source, &wire, &wire.accountWire, "accessToken", "accessExpiresAt", "refreshToken", "refreshExpiresAt") != nil ||
		!validBearer(wire.AccessToken) || !validBearer(wire.RefreshToken) {
		return nil, ErrProtocol
	}
	access, err := parseAccountTime(wire.AccessExpiresAt)
	refresh, refreshErr := parseAccountTime(wire.RefreshExpiresAt)
	if err != nil || refreshErr != nil {
		return nil, ErrProtocol
	}
	return wire.withCredentials(Session{access: wire.AccessToken, refresh: wire.RefreshToken, accessExpires: access, refreshExpires: refresh}), nil
}

func decodeAccountPayload(source []byte, result any, wire *accountWire, additionalFields ...string) error {
	var fields map[string]json.RawMessage
	if contract.Decode(source, &fields) != nil {
		return ErrProtocol
	}
	required := append([]string{"account", "entitlements", "redemptionAvailable"}, additionalFields...)
	profileFields := []string{"accountId", "emailLabel", "membership", "expiresAt", "membershipState"}
	flag := fields["redemptionAvailable"]
	if string(flag) != "true" && string(flag) != "false" {
		return ErrProtocol
	}
	if exactObject(source, required, result) != nil ||
		exactObject(fields["account"], profileFields, &wire.Account) != nil ||
		string(fields["account"]) == "null" || !validProfile(wire.Account) || !validMembership(wire.Account.Membership) {
		return ErrProtocol
	}
	entitlements, err := validEntitlements(wire.Entitlements)
	wire.Entitlements = entitlements
	return err
}

func (wire accountWire) withCredentials(session Session) *Session {
	session.profile = wire.Account
	session.entitlements = wire.Entitlements
	session.redemptionAvailable = wire.RedemptionAvailable
	return &session
}

func validMembership(membership *Membership) bool {
	if membership == nil {
		return false
	}
	switch membership.Kind {
	case "none", "permanent":
		return membership.State == membership.Kind && membership.ExpiresAt == nil
	case "term":
		if membership.ExpiresAt == nil {
			return membership.State == "term_expired"
		}
		_, err := parseAccountTime(*membership.ExpiresAt)
		return err == nil && (membership.State == "term_active" || membership.State == "term_expired")
	default:
		return false
	}
}
func validAccountText(value string, maximum int) bool {
	return value != "" && utf8.ValidString(value) && len(utf16.Encode([]rune(value))) <= maximum && !strings.ContainsRune(value, 0)
}
func validProfile(profile Profile) bool {
	return validAccountText(profile.ID, 128) && (profile.Email == "" || validAccountText(profile.Email, 320) && strings.HasPrefix(profile.Email, "•••@"))
}
func validBearer(value string) bool {
	return len(value) > 0 && len(value) <= 4096 && bearerPattern.MatchString(value)
}
func parseAccountTime(value string) (time.Time, error) {
	if len(value) > 64 {
		return time.Time{}, ErrProtocol
	}
	parsed, err := time.Parse(time.RFC3339Nano, value)
	if err != nil || parsed.Unix() < 0 || parsed.Unix() > 253402300799 {
		return time.Time{}, ErrProtocol
	}
	return parsed.UTC(), nil
}
func validEntitlements(values []string) ([]string, error) {
	if values == nil || len(values) > 128 {
		return nil, ErrProtocol
	}
	seen := map[string]bool{}
	for _, value := range values {
		if !validAccountText(value, 128) || seen[value] {
			return nil, ErrProtocol
		}
		seen[value] = true
	}
	result := slices.Clone(values)
	slices.Sort(result)
	return result, nil
}
