package storage

import (
	"context"
	"database/sql"
	"errors"

	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SparseSeal struct {
	Members map[string]SparseMember
	Cut     SparsePack
}

func (s *SparseReplica) verifyEntry(entry v.SparseEnvelope) (string, SparseMember, error) {
	t := entry.Transaction
	member := s.members[t.Author]
	if t.Authorization != s.hello.Authorization {
		if s.previous == nil {
			return "", member, f.ErrDenied
		}
		id, old, err := s.previous.verifyEntry(entry)
		if err != nil {
			return "", old, err
		}
		if !s.sealed[id] {
			return "", old, f.ErrDenied
		}
		return id, old, nil
	}
	id, err := entry.Verify(s.hello, member.Key)
	if err != nil {
		return "", member, err
	}
	return id, member, member.check(t)
}

func (s *SparseReplica) attachHistory(ctx context.Context, seals []SparseSeal) error {
	if len(seals) == 0 {
		return nil
	}
	last := seals[len(seals)-1]
	cut := last.Cut.Checkpoint
	if cut.Hello.Space != s.hello.Space || last.Cut.Base != "" || len(cut.Entries) != cut.Watermark {
		return f.ErrDenied
	}
	for _, seal := range seals {
		if seal.Cut.Checkpoint.Hello.Authorization == s.hello.Authorization {
			return f.ErrDenied
		}
	}
	prior, err := s.root.sparsePolicy(ctx, cut.Hello, last.Members, s.authorize, seals[:len(seals)-1])
	if err != nil {
		return err
	}
	if err = prior.verifyPack(last.Cut); err != nil {
		return err
	}
	s.sealed = map[string]bool{}
	for _, entry := range cut.Entries {
		id, _, err := prior.verifyEntry(entry)
		if err != nil {
			return err
		}
		if s.sealed[id] {
			return f.ErrReuse
		}
		s.sealed[id] = true
	}
	for id := range prior.sealed {
		if !s.sealed[id] {
			return f.ErrParent
		}
	}
	s.previous = prior
	s.binding, err = v.SparseHash([]any{s.binding, prior.binding, last.Cut.Signature})
	return err
}

func (s *SparseReplica) advance(ctx context.Context, tx *sql.Tx, cut SparseCheckpoint) error {
	g, waiting, err := s.graph(ctx, cut.Entries)
	if err != nil {
		return err
	}
	if len(waiting) != 0 || len(g) != cut.Watermark {
		return f.ErrParent
	}
	originals, err := queryRows(ctx, tx, "SELECT id,envelope FROM sparse_journal")
	if err != nil {
		return err
	}
	for _, raw := range originals {
		row := raw.(map[string]any)
		id := row["id"].(string)
		if s.sealed[id] {
			continue
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO plugin_metadata VALUES('platform',?,?)", "sparse-review:"+id, row["envelope"]); err != nil {
			return err
		}
	}
	proof := ""
	if len(g) != 0 || len(originals) != 0 {
		proof, _, err = g.project(ctx, tx, 0)
		if err != nil {
			return err
		}
		if len(g) == 0 {
			proof = ""
		}
	}
	if proof != cut.Proof {
		return f.ErrConflict
	}
	if err = storeSparseJournal(ctx, tx, g, nil); err != nil {
		return err
	}
	hash, err := sparseExportHash(ctx, tx)
	if err != nil {
		return err
	}
	if hash != cut.ExportSHA256 {
		return f.ErrConflict
	}
	result, err := tx.ExecContext(ctx, "UPDATE sparse_replica SET binding=?,watermark=?,proof=? WHERE binding=?", s.binding, len(g), proof, s.previous.binding)
	if err != nil {
		return err
	}
	if n, err := result.RowsAffected(); err != nil || n != 1 {
		return errors.Join(f.ErrConflict, err)
	}
	return s.authorize(ctx, s.hello)
}

func (r *Root) PendingSparseReview(ctx context.Context) ([]v.SparseEnvelope, error) {
	var pending []v.SparseEnvelope
	err := r.sparseTx(ctx, false, func(tx *sql.Tx) error {
		rows, err := tx.QueryContext(ctx, "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'sparse-review:*' ORDER BY setting_key")
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var raw []byte
			if err = rows.Scan(&raw); err != nil {
				return err
			}
			entry, err := v.DecodeSparse(raw)
			if err != nil {
				return err
			}
			pending = append(pending, entry)
		}
		return rows.Err()
	})
	return pending, err
}
