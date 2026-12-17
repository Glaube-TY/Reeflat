package storage

import (
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"maps"
	"reflect"
	"slices"
)

type SparseReplica struct {
	root      *Root
	previous  *SparseReplica
	sealed    map[string]bool
	hello     v.SparseHello
	members   map[string]SparseMember
	binding   string
	authorize func(context.Context, v.SparseHello) error
}
type SparseCheckpoint struct {
	ExportSHA256 string
	Hello        v.SparseHello
	Entries      []v.SparseEnvelope
	Watermark    int
	Proof        string
}
type SparseOutcome struct {
	Status    string
	Missing   []string
	Watermark int
	Proof     string
}

func (r *Root) sparsePolicy(ctx context.Context, hello v.SparseHello, members map[string]SparseMember, authorize func(context.Context, v.SparseHello) error, seals []SparseSeal) (*SparseReplica, error) {
	if err := hello.Accept(hello); err != nil {
		return nil, err
	}
	if authorize == nil || len(members) == 0 {
		return nil, f.ErrDenied
	}
	hello.Features = slices.Clone(hello.Features)
	members = maps.Clone(members)
	policy := []any{hello}
	for _, id := range slices.Sorted(maps.Keys(members)) {
		m := members[id]
		policy = append(policy, id, m.Key, m.Source, m.Dataset, m.Schema, m.Lifecycle, m.Hub)
		for _, grants := range []f.Grants{m.Declared, m.Granted} {
			var allowed []string
			for scope, ok := range grants {
				if ok {
					body, err := sparseBody(scope)
					if err != nil {
						return nil, err
					}
					allowed = append(allowed, body)
				}
			}
			slices.Sort(allowed)
			policy = append(policy, allowed)
		}
		m.Key = slices.Clone(m.Key)
		m.Granted = maps.Clone(m.Granted)
		m.Declared = maps.Clone(m.Declared)
		members[id] = m
	}
	binding, err := v.SparseHash(policy)
	if err != nil {
		return nil, err
	}
	replica := &SparseReplica{root: r, hello: hello, members: members, binding: binding, authorize: authorize}
	if err = replica.attachHistory(ctx, seals); err != nil {
		return nil, err
	}
	return replica, nil
}
func (r *Root) BindSparse(ctx context.Context, hello v.SparseHello, members map[string]SparseMember, authorize func(context.Context, v.SparseHello) error, seals ...SparseSeal) (*SparseReplica, error) {
	if len(seals) > 64 {
		return nil, f.ErrDenied
	}
	replica, err := r.sparsePolicy(ctx, hello, members, authorize, seals)
	if err != nil {
		return nil, err
	}
	return replica.bind(ctx, seals)
}
func (replica *SparseReplica) bind(ctx context.Context, seals []SparseSeal) (*SparseReplica, error) {
	r, binding, authorize, hello := replica.root, replica.binding, replica.authorize, replica.hello
	if len(seals) > 0 {
		r.attachments.gate.Lock()
		defer r.attachments.gate.Unlock()
		if err := replica.verifyObjects(ctx, seals[len(seals)-1].Cut.Checkpoint.Entries); err != nil {
			return nil, err
		}
	}
	var err error
	err = r.sparseTransaction(ctx, true, true, func(tx *sql.Tx) error {
		if err := authorize(ctx, hello); err != nil {
			return err
		}
		var stored string
		err := tx.QueryRowContext(ctx, "SELECT binding FROM sparse_replica").Scan(&stored)
		if err == nil {
			if replica.previous != nil && stored == replica.previous.binding && len(seals) > 0 {
				cut := seals[len(seals)-1].Cut.Checkpoint

				return replica.advance(ctx, tx, cut)
			}
			if stored != binding {
				return f.ErrDenied
			}
			return nil
		}
		if !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		initial := binding
		if len(seals) > 0 {
			initial = replica.previous.binding
		}
		result, err := tx.ExecContext(ctx, "INSERT INTO sparse_replica SELECT 1,?,0,'' FROM sparse_clock WHERE NOT EXISTS(SELECT 1 FROM sparse_ids WHERE source NOT IN (SELECT source FROM record_collections))", initial)
		if err != nil {
			return err
		}
		if n, err := result.RowsAffected(); n != 1 || err != nil {
			return errors.Join(f.ErrConflict, err)
		}
		if len(seals) > 0 {
			return replica.advance(ctx, tx, seals[len(seals)-1].Cut.Checkpoint)
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return replica, nil
}

func (s *SparseReplica) load(ctx context.Context, tx *sql.Tx) ([]v.SparseEnvelope, error) {
	if err := s.authorize(ctx, s.hello); err != nil {
		return nil, err
	}
	rows, err := tx.QueryContext(ctx, "SELECT envelope FROM sparse_journal ORDER BY id")
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var entries []v.SparseEnvelope
	for rows.Next() {
		var raw []byte
		if err = rows.Scan(&raw); err != nil {
			return nil, err
		}
		entry, err := v.DecodeSparse(raw)
		if err != nil {
			return nil, err
		}
		entries = append(entries, entry)
	}
	return entries, rows.Err()
}

func (s *SparseReplica) graph(ctx context.Context, entries []v.SparseEnvelope) (sparseGraph, map[string]*sparseEvent, error) {
	waiting := map[string]*sparseEvent{}
	requests := map[string]string{}
	authors := map[string]SparseMember{}
	for _, entry := range entries {
		t := entry.Transaction
		id, member, err := s.verifyEntry(entry)
		if err != nil {
			return nil, nil, err
		}
		authors[id] = member
		if prev := requests[t.Request]; prev != "" && prev != id {
			return nil, nil, f.ErrReuse
		}
		requests[t.Request] = id
		waiting[id] = &sparseEvent{SparseEnvelope: entry, id: id}
	}
	var ordered sparseGraph
	known := map[string]bool{}
	for len(waiting) > 0 {
		if err := ctx.Err(); err != nil {
			return nil, nil, err
		}
		before := len(waiting)
		for _, id := range slices.Sorted(maps.Keys(waiting)) {
			e := waiting[id]
			t := e.Transaction
			if slices.ContainsFunc(t.Parents, func(p string) bool { return !known[p] }) {
				continue
			}
			prior, seen, err := ordered.basis(t.Parents)
			if err != nil {
				return nil, nil, err
			}
			if t.Authorization == s.hello.Authorization {
				for sealed := range s.sealed {
					if !seen[sealed] {
						return nil, nil, f.ErrParent
					}
				}
			}
			prior.isolate()
			e.past = seen
			deps, err := e.derive(prior, authors[id])
			if err != nil {
				return nil, nil, err
			}
			if !reflect.DeepEqual(deps, t.Dependencies) {
				return nil, nil, f.ErrDependencies
			}
			ordered = append(ordered, e)
			delete(waiting, id)
			known[id] = true
		}
		if before == len(waiting) {
			break
		}
	}
	if len(waiting) > 128 {
		return nil, nil, f.ErrTooLarge
	}
	if len(waiting) > 0 {
		body, err := json.Marshal(waiting)
		if err != nil || len(body) > 8<<20 {
			return nil, nil, f.ErrTooLarge
		}
	}
	ordered.isolate()
	return ordered, waiting, nil
}

func sparseExportHash(ctx context.Context, tx *sql.Tx) (string, error) {
	hash := sha256.New()
	if err := sparseExportWriter(ctx, hash, nil, nil, true)(tx); err != nil {
		return "", err
	}
	return hex.EncodeToString(hash.Sum(nil)), nil
}
func (s *SparseReplica) Checkpoint(ctx context.Context, peer v.SparseHello) (SparseCheckpoint, error) {
	var cp SparseCheckpoint
	if err := s.hello.Accept(peer); err != nil {
		return cp, err
	}
	err := s.root.sparseTx(ctx, false, func(tx *sql.Tx) error {
		entries, err := s.load(ctx, tx)
		if err != nil {
			return err
		}
		g, pending, err := s.graph(ctx, entries)
		if err != nil {
			return err
		}
		if len(pending) != 0 {
			return f.ErrParent
		}
		cp.Hello = s.hello
		cp.Hello.Features = slices.Clone(s.hello.Features)
		for _, e := range g {
			cp.Entries = append(cp.Entries, e.SparseEnvelope)
		}
		if err = tx.QueryRowContext(ctx, "SELECT watermark,proof FROM sparse_replica WHERE binding=?", s.binding).Scan(&cp.Watermark, &cp.Proof); err != nil {
			return err
		}
		if cp.Watermark != len(g) {
			return f.ErrConflict
		}
		cp.ExportSHA256, err = sparseExportHash(ctx, tx)
		return err
	})
	if err != nil {
		return SparseCheckpoint{}, err
	}
	return cp, nil
}
func (s *SparseReplica) Prepare(ctx context.Context, author, request, basis string, ops ...v.SparseOperation) (v.SparseTransaction, error) {
	var t v.SparseTransaction
	cp, err := s.Checkpoint(ctx, s.hello)
	if err != nil {
		return t, err
	}
	if cp.Proof != basis {
		for _, original := range cp.Entries {
			prior := original.Transaction
			if prior.Request == request {
				if prior.Author != author || !reflect.DeepEqual(prior.Operations, ops) {
					return t, f.ErrReuse
				}
				return prior, nil
			}
		}
		return t, f.ErrBasis
	}
	prior, _, err := s.graph(ctx, cp.Entries)
	if err != nil {
		return t, err
	}
	member := s.members[author]
	t = v.SparseTransaction{Space: s.hello.Space, Epoch: s.hello.Epoch, Authorization: s.hello.Authorization, Author: author, Dataset: member.Dataset, Request: request, Parents: prior.tips(), Operations: ops}
	e := sparseEvent{SparseEnvelope: v.SparseEnvelope{Transaction: t}}
	t.Dependencies, err = e.derive(prior, member)
	return t, err
}
func (s *SparseReplica) Commit(ctx context.Context, author, request, basis string, key ed25519.PrivateKey, ops ...v.SparseOperation) (v.SparseEnvelope, SparseOutcome, error) {
	t, err := s.Prepare(ctx, author, request, basis, ops...)
	if err != nil {
		return v.SparseEnvelope{}, SparseOutcome{}, err
	}
	entry, err := t.Sign(key)
	if err != nil {
		return entry, SparseOutcome{}, err
	}
	outcome, err := s.accept(ctx, s.hello, []v.SparseEnvelope{entry}, &basis, nil)
	return entry, outcome, err
}
func (s *SparseReplica) Receive(ctx context.Context, peer v.SparseHello, entries ...v.SparseEnvelope) (SparseOutcome, error) {
	return s.accept(ctx, peer, entries, nil, nil)
}
func (s *SparseReplica) accept(ctx context.Context, peer v.SparseHello, entries []v.SparseEnvelope, basis *string, end *SparseCheckpoint) (SparseOutcome, error) {
	var outcome SparseOutcome
	if err := s.hello.Accept(peer); err != nil {
		return outcome, err
	}
	s.root.attachments.gate.RLock()
	defer s.root.attachments.gate.RUnlock()
	if err := s.verifyObjects(ctx, entries); err != nil {
		return outcome, err
	}
	err := s.root.sparseTransaction(ctx, true, true, func(tx *sql.Tx) error {
		old, err := s.load(ctx, tx)
		if err != nil {
			return err
		}
		if err = tx.QueryRowContext(ctx, "SELECT watermark,proof FROM sparse_replica WHERE binding=?", s.binding).Scan(&outcome.Watermark, &outcome.Proof); err != nil {
			return err
		}
		if basis != nil && *basis != outcome.Proof && (end != nil || len(entries) != 1 || !slices.ContainsFunc(old, func(e v.SparseEnvelope) bool { return reflect.DeepEqual(e, entries[0]) })) {
			return f.ErrConflict
		}
		g, pending, err := s.graph(ctx, append(old, entries...))
		if err != nil {
			return err
		}
		outcome.Status = "applied"
		missing := map[string]bool{}
		known := map[string]bool{}
		for _, e := range g {
			known[e.id] = true
			if e.blocked != "" {
				outcome.Status = "isolated"
			}
		}
		for _, e := range pending {
			for _, id := range e.Transaction.Parents {
				if !known[id] && pending[id] == nil {
					missing[id] = true
				}
			}
		}
		if len(pending) > 0 {
			if end != nil || basis != nil {
				return f.ErrParent
			}
			outcome.Status = "pending"
			outcome.Missing = slices.Sorted(maps.Keys(missing))
			for _, entry := range entries {
				id, _, err := s.verifyEntry(entry)
				if err != nil {
					return err
				}
				raw, err := sparseBody(entry)
				if err != nil {
					return err
				}
				if _, err = tx.ExecContext(ctx, "INSERT OR IGNORE INTO sparse_journal VALUES(?,?,?,1,'')", id, entry.Transaction.Request, raw); err != nil {
					return err
				}
			}
			var count, size int
			if err = tx.QueryRowContext(ctx, "SELECT count(*),coalesce(sum(length(CAST(envelope AS BLOB))),0) FROM sparse_journal WHERE pending=1").Scan(&count, &size); err != nil {
				return err
			}
			if count > 128 || size > 8<<20 {
				return f.ErrTooLarge
			}
			return s.authorize(ctx, s.hello)
		}
		if len(g)+len(pending) == len(old) {
			outcome.Status = "duplicate"
		}
		if len(g) != outcome.Watermark {
			proof, conflicted, err := g.project(ctx, tx, outcome.Watermark)
			if err != nil {
				return err
			}
			outcome.Proof = proof
			outcome.Watermark = len(g)
			if conflicted && outcome.Status == "applied" {
				outcome.Status = "conflict"
			}
		}
		if end != nil && (end.Watermark != outcome.Watermark || end.Proof != outcome.Proof) {
			return f.ErrConflict
		}
		if err = storeSparseJournal(ctx, tx, g, pending); err != nil {
			return err
		}
		if end != nil {
			actual, err := sparseExportHash(ctx, tx)
			if err != nil {
				return err
			}
			if actual != end.ExportSHA256 {
				return f.ErrConflict
			}
		}
		if err = s.authorize(ctx, s.hello); err != nil {
			return err
		}
		_, err = tx.ExecContext(ctx, "UPDATE sparse_replica SET watermark=?,proof=?", outcome.Watermark, outcome.Proof)
		return err
	})
	if err != nil {
		return SparseOutcome{}, err
	}
	return outcome, nil
}
func storeSparseJournal(ctx context.Context, tx *sql.Tx, g sparseGraph, pending map[string]*sparseEvent) error {
	if _, err := tx.ExecContext(ctx, "DELETE FROM sparse_journal"); err != nil {
		return err
	}
	for _, e := range append(g, slices.Collect(maps.Values(pending))...) {
		raw, err := sparseBody(e.SparseEnvelope)
		if err != nil {
			return err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_journal VALUES(?,?,?,?,?)", e.id, e.Transaction.Request, raw, pending[e.id] != nil, e.blocked); err != nil {
			return err
		}
	}
	return nil
}
