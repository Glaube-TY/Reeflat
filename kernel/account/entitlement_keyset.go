package account

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var ErrEntitlementKeyUnknown = errors.New("entitlement_key_unknown")
var ErrEntitlementKeyRetired = errors.New("entitlement_key_retired")

type entitlementKeyset struct {
	MinGeneration int                 `json:"minGeneration"`
	Keys          []contract.TrustKey `json:"keys"`
}

type entitlementKeyCache struct {
	Ring entitlementKeyset            `json:"ring"`
	Seen map[string]contract.TrustKey `json:"seen"`
}

func decodeKeyset(source []byte) (entitlementKeyset, error) {
	var out entitlementKeyset
	var wire struct {
		MinGeneration int               `json:"minGeneration"`
		Keys          []json.RawMessage `json:"keys"`
	}
	if len(source) > 65536 || exactObject(source, []string{"minGeneration", "keys"}, &wire) != nil {
		return out, ErrProtocol
	}
	out.MinGeneration = wire.MinGeneration
	for _, row := range wire.Keys {
		var k contract.TrustKey
		if exactObject(row, []string{"purpose", "keyId", "algorithm", "publicKey", "status", "generation"}, &k) != nil {
			return out, ErrProtocol
		}
		out.Keys = append(out.Keys, k)
	}
	if !out.valid() {
		return entitlementKeyset{}, ErrProtocol
	}
	return out, nil
}
func (set entitlementKeyset) valid() bool {
	if set.MinGeneration < 1 || set.MinGeneration > 2147483647 {
		return false
	}
	for _, row := range set.Keys {
		if row.Status == "active" && row.Generation >= set.MinGeneration {
			_, err := contract.SelectTrustKey(set.Keys, contract.EntitlementPurpose, row.KeyID, set.MinGeneration)
			return err == nil
		}
	}
	return false
}

const maxSeenEntitlementKeys = 1024

func updateEntitlementCache(prior entitlementKeyCache, ring entitlementKeyset) (entitlementKeyCache, error) {
	if !ring.valid() || ring.MinGeneration < prior.Ring.MinGeneration {
		return prior, ErrProtocol
	}
	out := entitlementKeyCache{Ring: ring, Seen: make(map[string]contract.TrustKey, len(prior.Seen)+len(ring.Keys))}
	materials := make(map[string]string, len(prior.Seen)+len(ring.Keys))
	for id, k := range prior.Seen {
		out.Seen[id] = k
		materials[k.PublicKey] = id
	}
	for _, k := range ring.Keys {
		if id, exists := materials[k.PublicKey]; exists && id != k.KeyID {
			return prior, ErrProtocol
		}
		if old, exists := prior.Seen[k.KeyID]; exists {
			if old.PublicKey != k.PublicKey || k.Generation != old.Generation || old.Status == "revoked" && k.Status != "revoked" {
				return prior, ErrProtocol
			}
		}
		out.Seen[k.KeyID] = k
		materials[k.PublicKey] = k.KeyID
	}
	if len(out.Seen) > maxSeenEntitlementKeys {
		return prior, ErrProtocol
	}
	return out, nil
}

func entitlementHint(token string) (string, error) {
	if len(token) > 16384 {
		return "", ErrProtocol
	}
	payload, _, ok := strings.Cut(token, ".")
	if !ok {
		return "", ErrProtocol
	}
	raw, err := base64.RawURLEncoding.Strict().DecodeString(payload)
	if err != nil {
		return "", ErrProtocol
	}
	var hint map[string]json.RawMessage
	if contract.Decode(raw, &hint) != nil {
		return "", ErrProtocol
	}
	var id string
	if json.Unmarshal(hint["keyId"], &id) != nil || !contract.ValidTrustID(id) {
		return "", ErrProtocol
	}
	return id, nil
}

func (cache entitlementKeyCache) key(id string) (EntitlementKey, error) {
	if seen, ok := cache.Seen[id]; ok && (seen.Status == "revoked" || seen.Generation < cache.Ring.MinGeneration) {
		return EntitlementKey{}, ErrEntitlementKeyRetired
	}
	chosen, err := contract.SelectTrustKey(cache.Ring.Keys, contract.EntitlementPurpose, id, cache.Ring.MinGeneration)
	if err != nil {
		return EntitlementKey{}, ErrEntitlementKeyUnknown
	}
	return EntitlementKey{chosen.Algorithm, chosen.KeyID, chosen.PublicKey}, nil
}

// RefreshEntitlementKeys accepts a complete, monotonic ring only from this client's
// configured HTTPS issuer. Good cached state is not erased by an unsuccessful refresh.
func (c *Client) RefreshEntitlementKeys(ctx context.Context) error {
	return c.refreshEntitlementKeys(ctx, false)
}

func (c *Client) refreshEntitlementKeys(ctx context.Context, unknown bool) error {
	c.keyMu.Lock()
	if active := c.keyFlight; active != nil {
		c.keyMu.Unlock()
		select {
		case <-active:
			c.keyMu.Lock()
			defer c.keyMu.Unlock()
			return c.keyRefreshErr
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	now := time.Now()
	if unknown {
		if !c.keyUnknownAttempt.IsZero() && now.Sub(c.keyUnknownAttempt) < 10*time.Second {
			c.keyMu.Unlock()
			return ErrEntitlementKeyUnknown
		}
		c.keyUnknownAttempt = now
	} else {
		if !c.keySuccess.IsZero() && now.Sub(c.keySuccess) < 30*time.Second {
			c.keyMu.Unlock()
			return nil
		}
		if !c.keyAttempt.IsZero() && now.Sub(c.keyAttempt) < 10*time.Second {
			err := c.keyRefreshErr
			c.keyMu.Unlock()
			return err
		}
	}
	c.keyAttempt = now
	c.keyFlight = make(chan struct{})
	c.keyMu.Unlock()
	source, err := c.send(ctx, http.MethodGet, "/api/entitlement-key", "", nil)
	var ring entitlementKeyset
	if err == nil {
		ring, err = decodeKeyset(source)
	}
	c.keyMu.Lock()
	defer c.keyMu.Unlock()
	if err == nil {
		if disk := c.keyDisk.Load(); disk != nil {
			c.keyCache, err = disk.merge(ctx, c.keyCache, ring)
		} else {
			c.keyCache, err = updateEntitlementCache(c.keyCache, ring)
		}
	}
	if err == nil {
		c.keySuccess = time.Now()
	}
	c.keyRefreshErr = err
	close(c.keyFlight)
	c.keyFlight = nil
	return err
}

func (c *Client) readEntitlementCache(ctx context.Context) (entitlementKeyCache, error) {
	c.keyMu.Lock()
	defer c.keyMu.Unlock()
	if disk := c.keyDisk.Load(); disk != nil {
		saved, err := disk.read(ctx)
		if err != nil {
			return entitlementKeyCache{}, err
		}
		// A restored file must not move a process that has already observed a later ring backwards.
		if c.keyCache.Ring.MinGeneration != 0 {
			for id, existing := range c.keyCache.Seen {
				next, ok := saved.Seen[id]
				if !ok || next.PublicKey != existing.PublicKey || next.Generation != existing.Generation || existing.Status == "revoked" && next.Status != "revoked" {
					return entitlementKeyCache{}, ErrProtocol
				}
			}
			if saved.Ring.MinGeneration < c.keyCache.Ring.MinGeneration {
				return entitlementKeyCache{}, ErrProtocol
			}
		}
		c.keyCache = saved
	}
	return c.keyCache, nil
}

// verifyIssuerEntitlement checks the signed scope and uses the external key hint
// only to select a candidate; the credential cannot establish its own trust.
func (c *Client) verifyIssuerEntitlement(ctx context.Context, token, issuer, accountID, deviceID, spaceID string, now time.Time, anchor *EntitlementKey, refresh bool) (*Proof, error) {
	if issuer != c.base.Host {
		return nil, ErrProtocol
	}
	id, err := entitlementHint(token)
	if err != nil {
		return nil, err
	}
	cache, err := c.readEntitlementCache(ctx)
	if err != nil {
		return nil, err
	}
	key, err := cache.key(id)
	if refresh && errors.Is(err, ErrEntitlementKeyUnknown) {
		call, cancel := context.WithTimeout(ctx, 3*time.Second)
		defer cancel()
		_ = c.refreshEntitlementKeys(call, true)
		cache, err = c.readEntitlementCache(ctx)
		if err != nil {
			return nil, err
		}
		key, err = cache.key(id)
	}
	if err != nil {
		return nil, err
	}
	if anchor != nil {
		known, ok := cache.Seen[anchor.KeyID]
		if !ok || known.Algorithm != anchor.Algorithm || known.PublicKey != anchor.PublicKey {
			return nil, ErrEntitlementKeyUnknown
		}
	}
	claims, err := VerifyEntitlement(token, key, accountID, deviceID, spaceID, now)
	if err != nil || claims.Issuer != issuer {
		return nil, ErrProtocol
	}
	return &Proof{token, key, claims}, nil
}

// VerifyIssuerEntitlement is used by network admission with a bounded unknown-key refresh.
func (c *Client) VerifyIssuerEntitlement(ctx context.Context, token, issuer, accountID, deviceID, spaceID string, now time.Time) (EntitlementClaims, error) {
	proof, err := c.verifyIssuerEntitlement(ctx, token, issuer, accountID, deviceID, spaceID, now, nil, true)
	if err != nil {
		return EntitlementClaims{}, err
	}
	return proof.Claims(), nil
}

// RestoreTrustedPeerProof preserves the binding anchor and the historical sealed
// envelope while taking validation keys only from the trusted ring.
func (c *Client) RestoreTrustedPeerProof(source []byte, issuer, accountID, deviceID, spaceID string, now time.Time, anchor EntitlementKey) (*Proof, error) {
	var wire struct {
		Token string         `json:"token"`
		Key   EntitlementKey `json:"key"`
	}
	if len(source) > 32768 || exactObject(source, []string{"token", "key"}, &wire) != nil {
		return nil, ErrProtocol
	}
	proof, err := c.verifyIssuerEntitlement(c.life, wire.Token, issuer, accountID, deviceID, spaceID, now, &anchor, false)
	if err != nil {
		return nil, err
	}
	if proof.TrustedKey() != wire.Key {
		return nil, ErrProtocol
	}
	return proof, nil
}

// selectEntitlementKey resolves a key from the single strict keyset envelope.
func selectEntitlementKey(source []byte, token string, floor int) (EntitlementKey, error) {
	ring, err := decodeKeyset(source)
	if err != nil || floor < 1 || ring.MinGeneration < floor {
		return EntitlementKey{}, ErrProtocol
	}
	cache, err := updateEntitlementCache(entitlementKeyCache{}, ring)
	if err != nil {
		return EntitlementKey{}, err
	}
	id, err := entitlementHint(token)
	if err != nil {
		return EntitlementKey{}, err
	}
	return cache.key(id)
}
