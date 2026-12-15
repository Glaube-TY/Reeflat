package syncpeer

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type TextEdit struct {
	Parents  []string        `json:"parents"`
	Base     *syncv1.BlobRef `json:"base,omitempty"`
	Resolves string          `json:"resolves,omitempty"`
}

type TextBranch struct {
	ID string `json:"id"`
	TextEdit
	Body *syncv1.BlobRef `json:"body,omitempty"`
}

type TextConflict struct {
	Fingerprint string       `json:"fingerprint"`
	Kind        string       `json:"kind"`
	Ancestor    string       `json:"ancestor"`
	Branches    []TextBranch `json:"branches"`
}

type TextResult struct {
	Body     *syncv1.BlobRef `json:"body,omitempty"`
	Anchor   *syncv1.BlobRef `json:"anchor,omitempty"`
	Heads    []string        `json:"heads"`
	Conflict *TextConflict   `json:"conflict,omitempty"`
	Contents []byte          `json:"-"`
	base     []byte
}

func validateText(mutation Mutation) error {
	textChanges := 0
	for _, change := range mutation.Unit.Changes {
		if change.Wire() != "platform:managed-file" {
			continue
		}
		edit, present := mutation.Text[change.ID]
		body, hasBody := change.Fields["body"]
		if !present && !hasBody {
			continue
		}
		if !present || change.Wire() != "platform:managed-file" ||
			!slices.IsSorted(edit.Parents) || len(edit.Parents) > MaxAuthors ||
			edit.Base != nil && (!edit.Base.Valid() || edit.Base.Bytes > syncv1.MaxMarkdownBytes) ||
			(len(edit.Parents) == 0) != (edit.Base == nil) ||
			edit.Resolves != "" && (len(edit.Parents) < 2 || !validFingerprint(edit.Resolves)) {
			return ErrInvalid
		}
		for index, parent := range edit.Parents {
			if !syncv1.ValidDigest(parent) || index > 0 && parent == edit.Parents[index-1] {
				return ErrInvalid
			}
		}
		if change.Op == "delete" {
			if hasBody || edit.Base == nil {
				return ErrInvalid
			}
		} else {
			var ref syncv1.TextRef
			if !hasBody || syncv1.Decode(body.Value, &ref) != nil ||
				ref.Bytes > syncv1.MaxMarkdownBytes || !slices.Contains(change.Blobs, syncv1.BlobRef{SHA256: ref.SHA256, Bytes: ref.Bytes}) ||
				(ref.BaseSHA256 == nil) != (edit.Base == nil) || edit.Base != nil && *ref.BaseSHA256 != edit.Base.SHA256 {
				return ErrInvalid
			}
		}
		textChanges++
	}
	if textChanges != len(mutation.Text) {
		return ErrInvalid
	}
	return nil
}

func validFingerprint(value string) bool {
	return len(value) == 71 && value[:7] == "sha256:" && syncv1.ValidDigest(value[7:])
}

func Branch(scope Scope, writer string, mutation Mutation, change syncv1.Change) (TextBranch, error) {
	edit, found := mutation.Text[change.ID]
	if !found {
		return TextBranch{}, ErrInvalid
	}
	node := TextBranch{TextEdit: edit}
	if change.Op != "delete" {
		var ref syncv1.TextRef
		if err := syncv1.Decode(change.Fields["body"].Value, &ref); err != nil {
			return node, err
		}
		node.Body = &syncv1.BlobRef{SHA256: ref.SHA256, Bytes: ref.Bytes}
	}
	identity, err := identityBytes("text-branch", []any{scope, change.EntityKey, writer, mutation.RequestID, edit, node.Body})
	node.ID = Digest(identity)
	return node, err
}

type textGraph struct {
	scope  Scope
	entity syncv1.EntityKey
	nodes  map[string]TextBranch
	check  map[string]uint8
	load   func(syncv1.BlobRef) ([]byte, error)
}

func ResolveText(ctx context.Context, scope Scope, entity syncv1.EntityKey, branches []TextBranch, load func(syncv1.BlobRef) ([]byte, error)) (TextResult, error) {
	graph := textGraph{scope: scope, entity: entity, nodes: map[string]TextBranch{}, check: map[string]uint8{}, load: load}
	parents := map[string]bool{}
	for _, branch := range branches {
		graph.nodes[branch.ID] = branch
		for _, parent := range branch.Parents {
			parents[parent] = true
		}
	}
	var active []string
	for _, id := range slices.Sorted(maps.Keys(graph.nodes)) {
		if err := graph.verify(ctx, id); err != nil {
			return TextResult{}, err
		}
		if !parents[id] {
			active = append(active, id)
		}
	}
	if len(active) == 0 || len(active) > MaxAuthors {
		return TextResult{}, ErrInvalid
	}
	return graph.render(ctx, active)
}

func (graph *textGraph) contents(ref syncv1.BlobRef) ([]byte, error) {
	if !ref.Valid() || ref.Bytes > syncv1.MaxMarkdownBytes {
		return nil, ErrInvalid
	}
	source, err := graph.load(ref)
	if err != nil {
		return nil, err
	}
	if int64(len(source)) != int64(ref.Bytes) || Digest(source) != ref.SHA256 || !utf8.Valid(source) {
		return nil, ErrInvalid
	}
	return source, nil
}

func (graph *textGraph) verify(ctx context.Context, id string) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if graph.check[id] == 2 {
		return nil
	}
	node, found := graph.nodes[id]
	if !found {
		return ErrWaiting
	}
	if graph.check[id] == 1 {
		return ErrInvalid
	}
	graph.check[id] = 1
	for _, parent := range node.Parents {
		if err := graph.verify(ctx, parent); err != nil {
			return err
		}
	}
	if node.Body != nil {
		if _, err := graph.contents(*node.Body); err != nil {
			return err
		}
	}
	if len(node.Parents) > 0 {
		var before TextResult
		if len(node.Parents) == 1 {
			parent := graph.nodes[node.Parents[0]]
			before = TextResult{Body: parent.Body, Anchor: parent.Base}
		} else {
			for _, parent := range node.Parents {
				ancestors := graph.ancestors(parent)
				for _, other := range node.Parents {
					if other != parent && ancestors[other] {
						return ErrInvalid
					}
				}
			}
			var err error
			before, err = graph.render(ctx, node.Parents)
			if err != nil {
				return err
			}
		}
		if node.Resolves != "" && (before.Conflict == nil || before.Conflict.Fingerprint != node.Resolves) {
			return ErrInvalid
		}
		if before.Conflict != nil && node.Resolves == "" {
			return ErrInvalid
		}
		anchor := before.Body
		if anchor == nil {
			anchor = before.Anchor
		}
		if node.Base == nil || (anchor == nil || *anchor != *node.Base) &&
			(node.Resolves == "" || *node.Base != bodyReference(before.base)) {
			return ErrInvalid
		}
	}
	graph.check[id] = 2
	return nil
}

func bodyReference(body []byte) syncv1.BlobRef {
	return syncv1.BlobRef{SHA256: Digest(body), Bytes: syncv1.Sequence(len(body))}
}

func (graph *textGraph) ancestors(root string) map[string]bool {
	seen := map[string]bool{}
	queue := []string{root}
	for len(queue) != 0 {
		id := queue[len(queue)-1]
		queue = queue[:len(queue)-1]
		if seen[id] {
			continue
		}
		seen[id] = true
		queue = append(queue, graph.nodes[id].Parents...)
	}
	return seen
}

func (graph *textGraph) render(ctx context.Context, active []string) (TextResult, error) {
	result := TextResult{Heads: active}
	if len(active) == 1 {
		result.Body = graph.nodes[active[0]].Body
		if result.Body == nil {
			result.Anchor = graph.nodes[active[0]].Base
			return result, nil
		}
		body, err := graph.contents(*result.Body)
		result.Contents = body
		return result, err
	}
	common := graph.ancestors(active[0])
	for _, id := range active[1:] {
		ancestors := graph.ancestors(id)
		maps.DeleteFunc(common, func(key string, _ bool) bool { return !ancestors[key] })
	}
	for _, id := range slices.Collect(maps.Keys(common)) {
		for _, parent := range graph.nodes[id].Parents {
			delete(common, parent)
		}
	}
	baseHeads := slices.Sorted(maps.Keys(common))
	var base []byte
	if len(baseHeads) != 0 {
		prior, err := graph.render(ctx, baseHeads)
		if err != nil {
			return result, err
		}
		base = prior.Contents
		if prior.Conflict != nil {
			base = prior.base
		}
	}
	var live [][]byte
	var versions []TextBranch
	for _, id := range active {
		node := graph.nodes[id]
		versions = append(versions, node)
		if node.Body == nil {
			continue
		}
		source, err := graph.contents(*node.Body)
		if err != nil {
			return result, err
		}
		live = append(live, source)
	}
	if len(live) == 0 {
		if len(baseHeads) > 0 {
			ref := bodyReference(base)
			result.Anchor = &ref
		}
		return result, nil
	}
	kind := "markdown_overlap"
	result.Contents = live[0]
	if len(live) != len(active) {
		kind = "markdown_delete_edit"
	} else if !slices.ContainsFunc(live, func(source []byte) bool { return !bytes.Equal(source, live[0]) }) {
		ref := bodyReference(result.Contents)
		result.Body = &ref
		return result, nil
	} else if len(baseHeads) != 0 {
		merged, err := syncv1.MergeMarkdownBranches(ctx, base, live)
		if err == nil {
			ref := bodyReference(merged)
			result.Body, result.Contents = &ref, merged
			return result, nil
		}
		if !errors.Is(err, syncv1.ErrTextConflict) {
			return result, err
		}
		result.Contents = base
	}
	anchor, _ := json.Marshal(baseHeads)
	ancestor := Digest(anchor)
	if len(baseHeads) == 1 {
		ancestor = baseHeads[0]
	}
	fingerprint, err := identityBytes("text-conflict", []any{graph.scope, graph.entity, ancestor, kind, active})
	ref := bodyReference(result.Contents)
	result.Body, result.base = &ref, base
	result.Conflict = &TextConflict{Fingerprint: "sha256:" + Digest(fingerprint), Kind: kind, Ancestor: ancestor, Branches: versions}
	return result, err
}
