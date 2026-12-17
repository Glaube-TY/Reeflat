package storage

import (
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/json"
	"errors"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SparsePack struct {
	Hub, Binding, Base string
	Checkpoint         SparseCheckpoint
	Signature          []byte
}

func (pack SparsePack) signingBytes() ([]byte, error) {
	pack.Signature = nil
	body, err := json.Marshal(pack)
	return append([]byte("reeflat/sparse-records@1/checkpoint\n"), body...), err
}
func (s *SparseReplica) verifyPack(pack SparsePack) error {
	if err := s.hello.Accept(pack.Checkpoint.Hello); err != nil {
		return err
	}
	member := s.members[pack.Hub]
	body, err := pack.signingBytes()
	if err != nil {
		return err
	}
	if !member.Hub || pack.Binding != s.binding || len(member.Key) != ed25519.PublicKeySize || !ed25519.Verify(member.Key, body, pack.Signature) {
		return f.ErrSignature
	}
	return nil
}
func (s *SparseReplica) Pack(ctx context.Context, peer v.SparseHello, hub string, key ed25519.PrivateKey, cut *SparsePack) (SparsePack, error) {
	cp, err := s.Checkpoint(ctx, peer)
	if err != nil {
		return SparsePack{}, err
	}
	p := SparsePack{Hub: hub, Binding: s.binding}
	if cut != nil {
		if err = s.verifyPack(*cut); err != nil {
			return p, err
		}
		if cut.Base != "" || cut.Checkpoint.Watermark != len(cut.Checkpoint.Entries) {
			return p, f.ErrParent
		}
		included := map[string]bool{}
		for _, entry := range cut.Checkpoint.Entries {
			hash, err := v.SparseHash(entry)
			if err != nil {
				return p, err
			}
			included[hash] = true
		}
		p.Base = cut.Checkpoint.Proof
		tail := []v.SparseEnvelope{}
		for _, entry := range cp.Entries {
			hash, err := v.SparseHash(entry)
			if err != nil {
				return p, err
			}
			if included[hash] {
				delete(included, hash)
			} else {
				tail = append(tail, entry)
			}
		}
		if len(included) != 0 {
			return p, f.ErrParent
		}
		cp.Entries = tail
	}
	p.Checkpoint = cp
	body, err := p.signingBytes()
	if err != nil {
		return SparsePack{}, err
	}
	if len(key) != ed25519.PrivateKeySize {
		return SparsePack{}, f.ErrSignature
	}
	p.Signature = ed25519.Sign(key, body)
	if err = s.verifyPack(p); err != nil {
		return SparsePack{}, err
	}
	return p, nil
}
func (s *SparseReplica) Import(ctx context.Context, stage *Root, cut, tail SparsePack) (SparseOutcome, error) {
	var empty SparseOutcome
	if stage == nil || stage == s.root {
		return empty, f.ErrInvalid
	}
	if err := s.verifyPack(cut); err != nil {
		return empty, err
	}
	if err := s.verifyPack(tail); err != nil {
		return empty, err
	}
	first, end := cut.Checkpoint, tail.Checkpoint
	if cut.Base != "" || tail.Base != first.Proof || len(first.Entries) != first.Watermark || end.Watermark != first.Watermark+len(end.Entries) {
		return empty, f.ErrParent
	}
	base, err := s.Checkpoint(ctx, s.hello)
	if err != nil {
		return empty, err
	}
	isolated, err := stage.BindSparse(ctx, s.hello, s.members, s.authorize)
	if err != nil {
		return empty, err
	}
	marker := func(phase string) error {
		return stage.sparseTransaction(ctx, true, true, func(tx *sql.Tx) error {
			db := stage.db["runtime"]
			if phase == "building" {
				var count int
				if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM sparse_journal").Scan(&count); err != nil {
					return err
				}
				if count != 0 {
					return f.ErrConflict
				}
				_, err := db.ExecContext(ctx, "INSERT INTO sparse_import VALUES(1,?,?,?,?,'building')", s.root.SpaceID(), base.Proof, first.Proof, end.Proof)
				return err
			}
			result, err := db.ExecContext(ctx, "UPDATE sparse_import SET phase=? WHERE target=? AND base=? AND cut=? AND endpoint=?", phase, s.root.SpaceID(), base.Proof, first.Proof, end.Proof)
			if err != nil {
				return err
			}
			if n, err := result.RowsAffected(); n != 1 || err != nil {
				return errors.Join(f.ErrConflict, err)
			}
			return nil
		})
	}
	if err = marker("building"); err != nil {
		return empty, err
	}
	if _, err = isolated.accept(ctx, first.Hello, first.Entries, nil, &first); err != nil {
		return empty, err
	}
	if err = marker("tail"); err != nil {
		return empty, err
	}
	if _, err = isolated.accept(ctx, end.Hello, end.Entries, &first.Proof, &end); err != nil {
		return empty, err
	}
	verified, err := isolated.Checkpoint(ctx, s.hello)
	if err != nil {
		return empty, err
	}
	if verified.Proof != end.Proof {
		return empty, f.ErrConflict
	}
	if err = marker("sealed"); err != nil {
		return empty, err
	}
	return s.accept(ctx, end.Hello, verified.Entries, &base.Proof, &end)
}
