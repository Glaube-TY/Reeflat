package syncv1

import (
	"bytes"
	"context"
	"errors"
	"sort"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/sergi/go-diff/diffmatchpatch"
)

const MaxMarkdownBytes = 4 << 20

var ErrTextConflict = errors.New("markdown_conflict")

type textHunk struct {
	first  int
	last   int
	insert []rune
}

func MergeMarkdown(base, current, incoming []byte, deadline time.Time) ([]byte, error) {
	if base == nil || current == nil || incoming == nil {
		return nil, ErrTextConflict
	}
	for _, source := range [][]byte{base, current, incoming} {
		if len(source) > MaxMarkdownBytes || bytes.Count(source, []byte("\n")) > 20000 || !utf8.Valid(source) {
			return nil, ErrTextConflict
		}
	}
	if time.Now().After(deadline) {
		return nil, ErrTextConflict
	}
	if bytes.Equal(base, current) {
		return bytes.Clone(incoming), nil
	}
	if bytes.Equal(base, incoming) || bytes.Equal(current, incoming) {
		return bytes.Clone(current), nil
	}

	tokens := markdownTokens{lines: []string{""}, symbols: map[string]rune{}}
	origin, left, right := tokens.encode(base), tokens.encode(current), tokens.encode(incoming)
	first, err := markdownHunks(origin, left, deadline)
	if err != nil {
		return nil, err
	}
	second, err := markdownHunks(origin, right, deadline)
	if err != nil {
		return nil, err
	}
	for _, other := range second {
		duplicate := false
		for _, ours := range first {
			if time.Now().After(deadline) {
				return nil, ErrTextConflict
			}
			if ours.first == other.first && ours.last == other.last && string(ours.insert) == string(other.insert) {
				duplicate = true
				break
			}
			if textHunksOverlap(ours, other) {
				return nil, ErrTextConflict
			}
		}
		if !duplicate {
			first = append(first, other)
		}
	}
	sort.Slice(first, func(i, j int) bool { return first[i].first < first[j].first })
	result := tokens.apply(origin, first)
	if time.Now().After(deadline) || len(result) > MaxMarkdownBytes {
		return nil, ErrTextConflict
	}
	return result, nil
}

func markdownHunks(origin, changed []rune, deadline time.Time) ([]textHunk, error) {
	remaining := time.Until(deadline)
	if remaining <= 0 {
		return nil, ErrTextConflict
	}
	diff := diffmatchpatch.New()
	diff.DiffTimeout = remaining
	changes := diff.DiffMainRunes(origin, changed, false)
	if time.Now().After(deadline) {
		return nil, ErrTextConflict
	}
	return decodeMarkdownHunks(origin, changed, changes)
}

func decodeMarkdownHunks(origin, changed []rune, changes []diffmatchpatch.Diff) ([]textHunk, error) {
	position, target := 0, 0
	var pending *textHunk
	hunks := []textHunk{}
	for _, change := range changes {
		symbols := []rune(change.Text)
		switch change.Type {
		case diffmatchpatch.DiffEqual:
			if pending != nil {
				hunks = append(hunks, *pending)
				pending = nil
			}
			if position+len(symbols) > len(origin) || target+len(symbols) > len(changed) ||
				string(origin[position:position+len(symbols)]) != change.Text || string(changed[target:target+len(symbols)]) != change.Text {
				return nil, ErrTextConflict
			}
			position += len(symbols)
			target += len(symbols)
		case diffmatchpatch.DiffDelete:
			if position+len(symbols) > len(origin) || string(origin[position:position+len(symbols)]) != change.Text {
				return nil, ErrTextConflict
			}
			if pending == nil {
				pending = &textHunk{first: position, last: position}
			}
			position += len(symbols)
			pending.last = position
		case diffmatchpatch.DiffInsert:
			if target+len(symbols) > len(changed) || string(changed[target:target+len(symbols)]) != change.Text {
				return nil, ErrTextConflict
			}
			if pending == nil {
				pending = &textHunk{first: position, last: position}
			}
			target += len(symbols)
			pending.insert = append(pending.insert, symbols...)
		default:
			return nil, ErrTextConflict
		}
	}
	if pending != nil {
		hunks = append(hunks, *pending)
	}
	if position != len(origin) || target != len(changed) {
		return nil, ErrTextConflict
	}
	return hunks, nil
}

type markdownTokens struct {
	lines   []string
	symbols map[string]rune
}

func (tokens *markdownTokens) encode(source []byte) []rune {
	text := string(source)
	result := []rune{}
	for len(text) != 0 {
		end := strings.IndexByte(text, '\n') + 1
		if end == 0 {
			end = len(text)
		}
		line := text[:end]
		text = text[end:]
		symbol, found := tokens.symbols[line]
		if !found {
			symbol = rune(len(tokens.lines)) + 0x10000
			tokens.symbols[line] = symbol
			tokens.lines = append(tokens.lines, line)
		}
		result = append(result, symbol)
	}
	return result
}

func (tokens *markdownTokens) apply(origin []rune, hunks []textHunk) []byte {
	var result bytes.Buffer
	write := func(symbols []rune) {
		for _, symbol := range symbols {
			result.WriteString(tokens.lines[symbol-0x10000])
		}
	}
	at := 0
	for _, hunk := range hunks {
		write(origin[at:hunk.first])
		write(hunk.insert)
		at = hunk.last
	}
	write(origin[at:])
	return result.Bytes()
}

var ErrMarkdownLimit = errors.New("markdown_merge_limit")

func MergeMarkdownBranches(ctx context.Context, base []byte, branches [][]byte) ([]byte, error) {
	for _, source := range append([][]byte{base}, branches...) {
		if len(source) > MaxMarkdownBytes || bytes.Count(source, []byte("\n")) > 20000 || !utf8.Valid(source) {
			return nil, ErrMarkdownLimit
		}
	}
	tokens := markdownTokens{lines: []string{""}, symbols: map[string]rune{}}
	origin := tokens.encode(base)
	diff := diffmatchpatch.New()
	diff.DiffTimeout = 0
	var hunks []textHunk
	for _, branch := range branches {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		changed := tokens.encode(branch)
		patches, err := decodeMarkdownHunks(origin, changed, diff.DiffMainRunes(origin, changed, false))
		if err != nil {
			return nil, ErrMarkdownLimit
		}
		hunks = append(hunks, patches...)
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	sort.Slice(hunks, func(i, j int) bool {
		if hunks[i].first != hunks[j].first {
			return hunks[i].first < hunks[j].first
		}
		return hunks[i].last < hunks[j].last
	})
	merged := hunks[:0]
	for _, hunk := range hunks {
		if len(merged) != 0 {
			last := merged[len(merged)-1]
			if last.first == hunk.first && last.last == hunk.last && string(last.insert) == string(hunk.insert) {
				continue
			}
			if textHunksOverlap(last, hunk) {
				return nil, ErrTextConflict
			}
		}
		merged = append(merged, hunk)
	}
	result := tokens.apply(origin, merged)
	if len(result) > MaxMarkdownBytes {
		return nil, ErrMarkdownLimit
	}
	return result, ctx.Err()
}

func textHunksOverlap(left, right textHunk) bool {
	switch {
	case left.first == left.last:
		return right.first <= left.first && left.first <= right.last
	case right.first == right.last:
		return left.first <= right.first && right.first <= left.last
	default:
		return left.first < right.last && right.first < left.last
	}
}
