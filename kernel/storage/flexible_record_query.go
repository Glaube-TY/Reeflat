package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"errors"
	"strconv"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type flexibleRecordCursor struct {
	Session    string `json:"session"`
	Query      string `json:"query"`
	Generation uint64 `json:"generation"`
	Offset     int    `json:"offset"`
}

type openRecordQuery struct {
	args []any
}

func (q *openRecordQuery) bind(value any) string {
	q.args = append(q.args, value)
	return "?" + strconv.Itoa(len(q.args))
}

func (q *openRecordQuery) field(field string) (value, kind string) {
	switch field {
	case "entityId":
		return "file_id", "'text'"
	case "revision":
		return "revision", "'number'"
	case "createdAt", "updatedAt", "deletedAt":
		column := map[string]string{"createdAt": "created_at", "updatedAt": "updated_at", "deletedAt": "deleted_at"}[field]
		return "strftime('%Y-%m-%dT%H:%M:%SZ'," + column + ",'unixepoch')", "CASE WHEN " + column + " IS NULL THEN 'null' ELSE 'text' END"
	}
	key := q.bind(field)
	source := " FROM json_each(payload) WHERE key=" + key
	return "(SELECT value" + source + " AND type NOT IN ('array','object'))",
		"coalesce((SELECT CASE type WHEN 'integer' THEN 'number' WHEN 'real' THEN 'number' ELSE type END" + source + "),'null')"
}

func (q *openRecordQuery) filter(filter RecordFilter) (string, error) {
	if !flexibleRecordKey(filter.Field) {
		return "", errors.New("invalid_argument")
	}
	encoded, err := contract.CanonicalJSON(filter.Value)
	if err != nil || len(encoded) == 0 || encoded[0] == '{' || encoded[0] == '[' {
		return "", errors.New("invalid_argument")
	}
	value, kind := q.field(filter.Field)
	arg := q.bind(string(encoded))
	bound := "json_extract(" + arg + ",'$')"
	wanted := "CASE json_type(" + arg + ") WHEN 'integer' THEN 'number' WHEN 'real' THEN 'number' ELSE json_type(" + arg + ") END"
	equal := "(" + kind + "=" + wanted + " AND " + value + " IS " + bound + ")"
	switch filter.Op {
	case "eq":
		return equal, nil
	case "ne":
		return "NOT " + equal, nil
	case "contains":
		if _, ok := filter.Value.(string); !ok {
			break
		}
		return "(" + kind + "='text' AND instr(lower(" + value + "),lower(" + bound + "))>0)", nil
	case "gt", "gte", "lt", "lte":
		if filter.Value == nil || encoded[0] == 't' || encoded[0] == 'f' {
			break
		}
		op := map[string]string{"gt": ">", "gte": ">=", "lt": "<", "lte": "<="}[filter.Op]
		return "(" + kind + "=" + wanted + " AND " + value + op + bound + ")", nil
	}
	return "", errors.New("invalid_argument")
}

func (q *openRecordQuery) where(request RecordListRequest) (string, string, error) {
	encoded, err := contract.MarshalJSON(map[string]any{"filters": request.Filters, "anyFilters": request.AnyFilters})
	if err != nil || len(encoded) > 7168 || len(request.Filters) > 32 || len(request.AnyFilters) > 8 {
		return "", "", errors.New("invalid_argument")
	}
	metadata, common := []string{"1"}, []string{"1"}
	for _, filter := range request.Filters {
		part, err := q.filter(filter)
		if err != nil {
			return "", "", err
		}
		if flexibleRecordMetadata(filter.Field) {
			metadata = append(metadata, part)
		} else {
			common = append(common, part)
		}
	}
	var alternatives []string
	count := len(request.Filters)
	for _, group := range request.AnyFilters {
		count += len(group)
		if len(group) == 0 || count > 32 {
			return "", "", errors.New("invalid_argument")
		}
		parts := make([]string, 0, len(group))
		for _, filter := range group {
			part, err := q.filter(filter)
			if err != nil {
				return "", "", err
			}
			parts = append(parts, part)
		}
		alternatives = append(alternatives, "("+strings.Join(parts, " AND ")+")")
	}
	if len(alternatives) > 0 {
		common = append(common, "("+strings.Join(alternatives, " OR ")+")")
	}
	return strings.Join(metadata, " AND "), strings.Join(common, " AND "), nil
}

func (q *openRecordQuery) statement(request RecordListRequest, limit, offset int) (string, error) {
	metadata, where, err := q.where(request)
	if err != nil {
		return "", err
	}
	sortValue := "created_at"
	if request.OrderBy != "" {
		sortValue, _ = q.field(request.OrderBy)
	}
	order := "sort_value IS NULL,sort_value ASC,file_id ASC"
	if request.Descending {
		order = "sort_value IS NULL,sort_value DESC,file_id DESC"
	}
	owned := "SELECT r.entity_id AS file_id,r.revision,r.created_at,r.updated_at,r.deleted_at," + openValuesSQL + " AS payload FROM sparse_records r JOIN entity_ownerships o ON o.entity_id=r.entity_id JOIN record_collections c ON c.collection=r.collection AND json_extract(c.declaration,'$.open')=1 WHERE r.collection=?1 AND o.data_class=\x27module\x27 AND o.owner_domain_key=?2 AND o.entity_type_key=?3 AND o.container_entity_id IS NULL AND o.purged_at IS NULL AND r.deleted=?4"
	return "WITH owned AS (" + owned + ")," +
		"records AS MATERIALIZED (SELECT owned.* FROM owned WHERE " + metadata + ")," +
		"filtered AS MATERIALIZED (SELECT *, " + sortValue + " AS sort_value FROM records WHERE " + where + ")," +
		"page AS (SELECT * FROM filtered ORDER BY " + order + " LIMIT " + q.bind(limit+1) + " OFFSET " + q.bind(offset) + ")," +
		"total AS (SELECT count(*) AS n FROM filtered) " +
		"SELECT n,file_id,revision,created_at,updated_at,deleted_at,payload FROM total LEFT JOIN page ON true ORDER BY " + order, nil
}

func (s *Session) listFlexibleRecords(ctx context.Context, request RecordListRequest) (RecordPage, error) {
	if !flexibleTypeKey(request.TypeKey) || request.Limit < 0 || request.Limit > 128 ||
		request.OrderBy != "" && !flexibleRecordKey(request.OrderBy) {
		return RecordPage{}, errors.New("invalid_argument")
	}
	hidden := s.hiddenFields(request.TypeKey)
	if hidden[request.OrderBy] {
		return RecordPage{}, ErrForbidden
	}
	for _, group := range append(request.AnyFilters[:len(request.AnyFilters):len(request.AnyFilters)], request.Filters) {
		for _, filter := range group {
			if hidden[filter.Field] {
				return RecordPage{}, ErrForbidden
			}
		}
	}
	limit := request.Limit
	if limit == 0 {
		limit = 25
	}
	cursor := request.Cursor
	request.Cursor = nil
	encoded, err := contract.MarshalJSON(request)
	if err != nil || len(encoded) > 7680 {
		return RecordPage{}, errors.New("invalid_argument")
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !s.DataReadAllowed() {
		return RecordPage{}, ErrForbidden
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return RecordPage{}, err
	}
	position := flexibleRecordCursor{Session: s.cursorContext, Query: digest(encoded), Generation: r.stateGeneration}
	if cursor != nil {
		var received flexibleRecordCursor
		if len(*cursor) > 1024 {
			return RecordPage{}, errors.New("invalid_argument")
		}
		raw, err := base64.URLEncoding.DecodeString(*cursor)
		if err != nil || contract.Decode(raw, &received) != nil || received.Session != position.Session || received.Query != position.Query || received.Offset < 0 {
			return RecordPage{}, errors.New("invalid_argument")
		}
		if received.Generation != position.Generation {
			return RecordPage{}, ErrConflict
		}
		position.Offset = received.Offset
	}

	q := openRecordQuery{args: []any{recordCollectionID(s.owner, request.TypeKey), s.owner, request.TypeKey, request.Deleted}}
	query, err := q.statement(request, limit, position.Offset)
	if err != nil {
		return RecordPage{}, err
	}
	db := r.db["state"]
	rows, err := db.QueryContext(ctx, query, q.args...)
	if err != nil {
		return RecordPage{}, err
	}
	defer rows.Close()
	page := RecordPage{Items: []map[string]any{}, QueryVector: map[string]map[string]any{"platform": {"epoch": r.stateID, "revision": r.stateGeneration}}}
	for rows.Next() {
		var id, values sql.NullString
		var revision, created, updated, deleted sql.NullInt64
		if err := rows.Scan(&page.TotalCount, &id, &revision, &created, &updated, &deleted, &values); err != nil {
			return RecordPage{}, err
		}
		if !id.Valid || len(page.Items) == limit {
			break
		}
		var fields map[string]any
		if !values.Valid || contract.Decode([]byte(values.String), &fields) != nil {
			return RecordPage{}, ErrIncompatible
		}
		for key := range hidden {
			delete(fields, key)
		}
		item := flexibleRecordResult(fields, id.String, revision.Int64, created.Int64, updated.Int64, deleted.Valid)
		page.Items = append(page.Items, item)
		copyPosition := position
		copyPosition.Offset += len(page.Items)
		if int64(copyPosition.Offset) < page.TotalCount {
			text, err := contract.MarshalJSON(copyPosition)
			if err != nil {
				return RecordPage{}, err
			}
			next := base64.URLEncoding.EncodeToString(text)
			page.NextCursor = &next
		} else {
			page.NextCursor = nil
		}
		encoded, err := contract.MarshalJSON(page)
		if err != nil {
			return RecordPage{}, err
		}
		if len(encoded) > maxRecordReplyBytes {
			if len(page.Items) == 1 {
				return RecordPage{}, ErrBodyTooLarge
			}
			page.Items = page.Items[:len(page.Items)-1]
			copyPosition.Offset--
			text, err := contract.MarshalJSON(copyPosition)
			if err != nil {
				return RecordPage{}, err
			}
			next := base64.URLEncoding.EncodeToString(text)
			page.NextCursor = &next
			break
		}
	}
	if err := rows.Err(); err != nil {
		return RecordPage{}, err
	}
	if err := s.Current(); err != nil {
		return RecordPage{}, err
	}
	return page, nil
}
