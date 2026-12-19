package catalog

import (
	"context"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (h *Host) coldBinding(ctx context.Context) (*storage.SyncBinding, error) {
	if access := h.syncAccount.Load(); access == nil || access.life == nil || h.account == nil {
		return nil, nil
	}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "client" || binding.Paused || h.root.SpaceJoinPending() {
		return nil, err
	}
	if err := h.root.ColdEligible(ctx, binding.Epoch); err != nil {
		if errors.Is(err, storage.ErrSpaceNotEmpty) {
			return nil, nil
		}
		return nil, err
	}
	return binding, nil
}

func (h *Host) initializeCold(ctx context.Context) error {
	binding, err := h.coldBinding(ctx)
	if err != nil || binding == nil {
		return err
	}
	for _, address := range []string{binding.Address, binding.RemoteAddress} {
		if address == "" {
			continue
		}
		client, err := syncHTTP(address, binding.ServerKey, address == binding.Address)
		if err != nil {
			return err
		}
		link := &syncLink{base: strings.TrimSuffix(address, "/"), client: client, binding: *binding}
		work, cancel := context.WithTimeout(h.syncMetrics.Work(ctx), 10*time.Minute)
		domains, err := h.authenticateSyncLink(work, link)
		if err != nil {
			cancel()
			client.CloseIdleConnections()
			if address == binding.Address && binding.RemoteAddress != "" {
				continue
			}
			return err
		}
		_, err = h.coldStart(work, link, domains, func(ctx context.Context) error {
			_, err := h.authenticateSyncLink(ctx, link)
			return err
		})
		cancel()
		client.CloseIdleConnections()
		return err
	}
	return nil
}

func (link *syncLink) coldProbe(ctx context.Context) (*syncv1.ColdCut, error) {
	defer syncv1.Measure(ctx, "cold.probe")()
	response, err := link.request(ctx, http.MethodGet, "/cold-v1", nil, 0, "")
	if err != nil {
		return nil, err
	}
	defer response.Body.Close()
	if response.StatusCode == http.StatusTooManyRequests {
		return nil, responseFailure(response)
	}
	if response.StatusCode == http.StatusNotFound {
		return nil, nil
	}
	raw, err := io.ReadAll(io.LimitReader(response.Body, 4097))
	if err != nil || len(raw) > 4096 {
		return nil, errors.Join(storage.ErrIncompatible, err)
	}
	if response.StatusCode != http.StatusOK {
		var problem syncv1.ProtocolError
		if syncv1.Decode(raw, &problem) != nil {
			return nil, storage.ErrIncompatible
		}
		if response.StatusCode == http.StatusConflict && problem.Code == "cold_unavailable" {
			return nil, nil
		}
		problem.Status = response.StatusCode
		return nil, &problem
	}
	var cut syncv1.ColdCut
	if syncv1.Decode(raw, &cut) != nil || cut.Space != link.grant.SpaceID || cut.Epoch != link.binding.Epoch || cut.LatestSeq < link.grant.LatestSeq || cut.FloorSeq != link.grant.FloorSeq {
		return nil, storage.ErrIncompatible
	}
	return &cut, nil
}

func (h *Host) coldStart(ctx context.Context, link *syncLink, domains map[string]int, renew func(context.Context) error) (syncv1.Sequence, error) {
	if link.grant.Maintenance.Stage != "active" || link.grant.LatestSeq == 0 {
		return 0, nil
	}
	cut, err := link.coldProbe(ctx)
	if err != nil || cut == nil {
		return 0, err
	}
	response, err := link.request(ctx, http.MethodGet, "/cold-v1/pack?cut="+cut.ID(), nil, 0, "")
	if err != nil {
		return 0, err
	}
	defer response.Body.Close()
	if response.StatusCode == http.StatusTooManyRequests {
		return 0, responseFailure(response)
	}
	if response.StatusCode != http.StatusOK || response.Header.Get("Content-Type") != syncv1.ColdMedia {
		return 0, storage.ErrIncompatible
	}
	var applied syncv1.Sequence
	err = h.root.ImportCold(ctx, *cut, domains, response.Body, func(ctx context.Context, c *storage.Root) (syncv1.ColdCut, error) {
		defer syncv1.Measure(ctx, "cold.tail")()
		if time.Now().After(link.renewAt) {
			if err := renew(ctx); err != nil {
				return *cut, err
			}
		}
		latest, err := link.coldProbe(ctx)
		if err != nil || latest == nil || latest.Generation != cut.Generation || latest.LatestSeq < cut.LatestSeq {
			return *cut, errors.Join(storage.ErrForbidden, err)
		}
		if latest.LatestSeq > cut.LatestSeq {
			if err := coldTail(ctx, c, link, domains, *cut, *latest); err != nil {
				return *cut, err
			}
			current, err := link.coldProbe(ctx)
			if err != nil || current == nil || current.Generation != cut.Generation || current.LatestSeq < latest.LatestSeq || current.LatestSeq == latest.LatestSeq && current.ID() != latest.ID() {
				return *cut, errors.Join(storage.ErrConflict, err)
			}
		}
		applied = latest.LatestSeq
		return *latest, nil
	})
	if err != nil {
		return 0, err
	}
	return applied, nil
}

func coldTail(ctx context.Context, c *storage.Root, link *syncLink, domains map[string]int, cut, latest syncv1.ColdCut) error {
	after, end, history := cut.LatestSeq, latest.LatestSeq, cut.History
	client := &Host{root: c}
	peer := syncv1.Peer{DeviceID: c.DeviceID(), Epoch: link.binding.Epoch}
	for after < end {
		var page syncv1.Page
		path := "/pull?afterSeq=" + strconv.FormatInt(int64(after), 10) + "&limit=" + strconv.Itoa(int(min(64, end-after)))
		status, err := link.exchange(ctx, http.MethodGet, path, nil, &page, true)
		if err != nil || status != http.StatusOK || page.Epoch != peer.Epoch || page.LatestSeq < end || len(page.Entries) == 0 || page.NextAfterSeq != after+syncv1.Sequence(len(page.Entries)) || page.NextAfterSeq > end {
			return errors.Join(storage.ErrConflict, err)
		}
		for _, raw := range page.Entries {
			history, err = c.ExtendColdHistory(history, raw)
			if err != nil {
				return err
			}
		}
		for len(page.Entries) > 0 {
			inputs, refs, err := storage.DecodeSyncPage(ctx, page.Entries, after+1)
			if err != nil {
				return err
			}
			if err := client.downloadSyncBlobs(ctx, link, peer, refs); err != nil {
				return err
			}
			n, err := c.ApplySyncPage(ctx, peer.Epoch, inputs, domains, nil)
			if err != nil {
				return err
			}
			if n < 1 || n > len(page.Entries) {
				return storage.ErrConflict
			}
			after += syncv1.Sequence(n)
			if link.boot != nil {
				link.boot.task.advance("", 0, int64(n))
			}
			page.Entries = page.Entries[n:]
		}
	}
	if history != latest.History {
		return storage.ErrConflict
	}
	return nil
}
