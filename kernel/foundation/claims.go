package foundation

import (
	"maps"
	"slices"
)

type UniqueKey struct {
	Dataset, Collection, Field, Normalized string
}
type Claim struct {
	Key             UniqueKey
	Record, Request string
}

func Contenders(claims []Claim) ([]Claim, error) {
	if len(claims) == 0 {
		return nil, ErrInvalid
	}
	key := claims[0].Key
	if !validID(key.Dataset) || !validID(key.Collection) || !validID(key.Field) || key.Normalized == "" {
		return nil, ErrInvalid
	}
	byRequest := map[string]Claim{}
	records := map[string]bool{}
	for _, claim := range claims {
		if claim.Key != key || !validID(claim.Record) || !validID(claim.Request) {
			return nil, ErrInvalid
		}
		if prior, seen := byRequest[claim.Request]; seen && prior != claim {
			return nil, ErrReuse
		}
		byRequest[claim.Request] = claim
		records[claim.Record] = true
	}
	candidates := make([]Claim, 0, len(byRequest))
	for _, id := range slices.Sorted(maps.Keys(byRequest)) {
		candidates = append(candidates, byRequest[id])
	}
	if len(records) > 1 {
		return candidates, ErrConflict
	}
	return candidates, nil
}
