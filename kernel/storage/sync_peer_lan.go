package storage

import (
	"context"
	"encoding/json"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

func (peer *PeerSync) Presence(ctx context.Context, endpoint syncpeer.LANAddress, notice string, now time.Time) (syncpeer.LANPresence, error) {
	if err := peer.Authorize(ctx, now); err != nil {
		return syncpeer.LANPresence{}, err
	}
	return syncpeer.SignPresence(peer.binding.Local, endpoint, notice, now, func(source []byte) ([]byte, error) { return peer.root.signSyncBytes(ctx, source) })
}

func (peer *PeerSync) VerifyPresence(ctx context.Context, presence syncpeer.LANPresence, now time.Time) error {
	if err := peer.Authorize(ctx, now); err != nil {
		return err
	}
	member, err := peer.member(ctx, presence.DeviceID)
	if err != nil {
		return err
	}
	return peer.binding.Trust.VerifyPresence(presence, member, now)
}

func (peer *PeerSync) LocalMember() syncpeer.SignedMember { return peer.binding.Local }

func (peer *PeerSync) VerifyHistoricalMember(record syncpeer.SignedMember) error {
	return peer.binding.Trust.VerifyMember(record)
}

func (peer *PeerSync) Membership(ctx context.Context, now time.Time) ([]syncpeer.SignedMember, error) {
	if err := peer.Authorize(ctx, now); err != nil {
		return nil, err
	}
	var result []syncpeer.SignedMember
	for _, kind := range []string{"author", "member"} {
		records, err := peerRows(ctx, peer.root.db["state"], peer.namespace(), kind)
		if err != nil {
			return nil, err
		}
		for _, record := range records {
			var member syncpeer.SignedMember
			if json.Unmarshal(record.Body, &member) != nil || peer.binding.Trust.VerifyMember(member) != nil {
				return nil, ErrIncompatible
			}
			result = append(result, member)
		}
	}
	slices.SortFunc(result, func(one, two syncpeer.SignedMember) int {
		if compare := strings.Compare(one.DeviceID, two.DeviceID); compare != 0 {
			return compare
		}
		if one.Revision < two.Revision {
			return -1
		}
		if one.Revision > two.Revision {
			return 1
		}
		return 0
	})
	result = slices.CompactFunc(result, func(one, two syncpeer.SignedMember) bool {
		return one.DeviceID == two.DeviceID && one.Revision == two.Revision
	})
	return result, nil
}
