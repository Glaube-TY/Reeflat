package storage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"unicode/utf16"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const maxRecordReplyBytes = 15 * 1024

func compilePluginStorage(declaration *contract.PluginDeclaration) (*ModulePlan, error) {
	if source := declaration.StorageJSON(); source != nil {
		return CompileModuleStorage(declaration.Key, source)
	}
	return nil, nil
}

func (r *Root) RequirePluginStorage(declaration *contract.PluginDeclaration) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.requirePluginStorage(declaration)
}

func (r *Root) requirePluginStorage(declaration *contract.PluginDeclaration) error {
	if r.closed.Load() || declaration == nil {
		return ErrForbidden
	}
	if issue := declaration.CompatibilityIssue(); issue != "" {
		return errors.New(issue)
	}
	plan, err := compilePluginStorage(declaration)
	if err != nil {
		return err
	}
	return r.checkPluginPlan(declaration, plan)
}
func (r *Root) checkPluginPlan(declaration *contract.PluginDeclaration, plan *ModulePlan) error {
	if plan != nil {
		for key := range plan.rows {
			if declaration.CollectionSchema(key) != nil {
				return contract.ErrUnsupportedDeclaration
			}
		}
	}
	approved := r.definition.modules[declaration.Key]
	if _, err := mergeRecordPlan(approved, plan); err != nil {
		return err
	}
	return nil
}

func (s *Session) DataReadAllowed() bool {
	return s.dataRead && s.Current() == nil
}
func (s *Session) hasTypedRecord(key string) bool {
	return s.dataPlan != nil && s.dataPlan.rows[key] != nil
}

func (s *Session) dataRowPlan(key string) (*RowPlan, error) {
	if !s.DataReadAllowed() {
		return nil, ErrForbidden
	}
	plan := s.recordView(key)
	if plan == nil {
		return nil, errors.New("invalid_argument")
	}
	return plan, nil
}

// Ownership is filtered before count, predicates, ordering and keyset pagination.
func (s *Session) dataSource(plan *RowPlan) (string, []any) {
	return plan.source() + " r JOIN entity_ownerships o ON o.entity_id=r." + quoteSQL(sqlField(plan.spec.idKey)) +
		" AND o.data_class='module' AND o.owner_domain_key=? AND o.entity_type_key=? AND o.container_entity_id IS NULL AND o.purged_at IS NULL", []any{s.owner, plan.spec.key}
}

type RecordGetRequest struct {
	WithHeads      bool   `json:"withHeads,omitempty"`
	TypeKey        string `json:"typeKey"`
	EntityID       string `json:"entityId"`
	IncludeDeleted bool   `json:"includeDeleted,omitempty"`
}

func (s *Session) GetRecord(ctx context.Context, request RecordGetRequest) (map[string]any, error) {
	plan, err := s.dataRowPlan(request.TypeKey)
	if err != nil {
		return nil, err
	}
	if !contract.IsID(request.EntityID) {
		return nil, errors.New("invalid_argument")
	}
	ctx, err = s.PrepareRecordContext(ctx, request.TypeKey)
	if err != nil {
		return nil, err
	}
	scope, err := s.recordScope(ctx, plan)
	if err != nil {
		return nil, err
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	verifyRead, err := r.guardStateRead(ctx, tx)
	if err != nil {
		return nil, err
	}
	from, args := s.dataSource(plan)
	args = append(args, request.EntityID)
	predicate := ""
	if !request.IncludeDeleted {
		predicate = " AND r.deleted_at IS NULL"
	}
	rows, err := queryRows(ctx, tx, "SELECT r.* FROM "+from+" WHERE r."+quoteSQL(sqlField(plan.spec.idKey))+"=?"+predicate+" LIMIT 1", args...)
	if err != nil {
		return nil, err
	}
	var result map[string]any
	if len(rows) != 0 {
		if scope != nil {
			if _, err := scope.source(rows[0].(map[string]any)); err != nil {
				return nil, err
			}
		}
		if err := r.requireNoSharedConflict(ctx, tx, s.owner+":"+plan.spec.key, request.EntityID); err != nil {
			return nil, err
		}
		result, err = plan.EncodeRow(rows[0].(map[string]any))
		if err != nil {
			return nil, errors.Join(ErrIncompatible, err)
		}
		if plan.open {
			var fields map[string]any
			if contract.Decode([]byte(result["valuesJson"].(string)), &fields) != nil {
				return nil, ErrIncompatible
			}
			delete(result, "valuesJson")
			for key, val := range fields {
				if s.hiddenFields(request.TypeKey)[key] {
					continue
				}
				result[key] = val
			}
		}
		if request.WithHeads {
			heads, err := plan.readHeads(ctx, tx, request.EntityID)
			if err != nil {
				return nil, err
			}
			for key := range s.hiddenFields(request.TypeKey) {
				delete(heads, key)
			}
			result = map[string]any{"record": result, "readHeads": heads}
		}
		encoded, err := contract.MarshalJSON(result)
		if err != nil || len(encoded) > maxRecordReplyBytes {
			return nil, ErrBodyTooLarge
		}
	}
	if len(rows) == 0 && scope == nil {
		if err := r.requireNoSharedConflict(ctx, tx, s.owner+":"+plan.spec.key, request.EntityID); err != nil {
			return nil, err
		}
	}
	if !s.DataReadAllowed() {
		return nil, ErrForbidden
	}
	if err := verifyRead(); err != nil {
		return nil, err
	}
	if err := s.RecordContextCurrent(ctx); err != nil {
		return nil, err
	}
	return result, tx.Commit()
}

type RecordFilter struct {
	Field string `json:"field"`
	Op    string `json:"op"`
	Value any    `json:"value"`
}
type RecordListRequest struct {
	TypeKey    string           `json:"typeKey"`
	Filters    []RecordFilter   `json:"filters,omitempty"`
	AnyFilters [][]RecordFilter `json:"anyFilters,omitempty"`
	Deleted    bool             `json:"deleted,omitempty"`
	Limit      int              `json:"limit,omitempty"`
	Cursor     *string          `json:"cursor,omitempty"`
	Descending bool             `json:"descending,omitempty"`
	OrderBy    string           `json:"orderBy,omitempty"`
}
type RecordPage struct {
	Items         []map[string]any          `json:"items"`
	NextCursor    *string                   `json:"nextCursor"`
	TotalCount    int64                     `json:"totalCount"`
	ConflictCount int64                     `json:"conflictCount,omitempty"`
	QueryVector   map[string]map[string]any `json:"queryVector"`
}
type recordCursor struct {
	Context, Binding, Module, Type, Filters, Epoch, Scope, Dependencies string
	Revision, Created                                                   int64
	ID                                                                  string
	Limit                                                               int
	Deleted                                                             bool
	Descending                                                          bool
	OrderBy                                                             string
	SortValue                                                           any
}

func recordPredicates(plan *RowPlan, filters []RecordFilter) ([]string, []any, string, error) {
	if len(filters) > 32 {
		return nil, nil, "", errors.New("invalid_argument")
	}
	descriptions := make([]any, len(filters))
	for i, filter := range filters {
		descriptions[i] = map[string]any{"field": filter.Field, "op": filter.Op, "value": filter.Value}
	}
	encoded, err := contract.CanonicalJSON(descriptions)
	if err != nil || len(encoded) > 7168 || len(filters) > 32 {
		return nil, nil, "", errors.New("invalid_argument")
	}
	predicates, args := []string{}, []any{}
	for _, filter := range filters {
		index := slices.IndexFunc(plan.columns, func(c rowColumn) bool { return c.field == filter.Field })
		if index < 0 {
			return nil, nil, "", errors.New("invalid_argument")
		}
		column := plan.columns[index]
		if filter.Op == "contains" {
			value, ok := filter.Value.(string)
			if !ok || plan.spec.fields[filter.Field].kind != "text" || len(utf16.Encode([]rune(value))) > 4096 {
				return nil, nil, "", errors.New("invalid_argument")
			}
			if _, err := column.decode(value); err != nil {
				return nil, nil, "", errors.New("invalid_argument")
			}
			predicates = append(predicates, "instr(lower(CAST(r."+quoteSQL(column.name)+" AS TEXT)),lower(?))>0")
			args = append(args, value)
			continue
		}
		operator := map[string]string{"eq": "IS", "ne": "IS NOT", "gt": ">", "gte": ">=", "lt": "<", "lte": "<="}[filter.Op]
		if operator == "" || filter.Op != "eq" && filter.Op != "ne" && (filter.Value == nil || column.kind == "bool" ||
			plan.spec.fields[filter.Field].kind == "reference" || filter.Field == plan.spec.idKey) {
			return nil, nil, "", errors.New("invalid_argument")
		}
		if text, ok := filter.Value.(string); ok && len(utf16.Encode([]rune(text))) > 4096 {
			return nil, nil, "", errors.New("invalid_argument")
		}
		value, err := column.decode(filter.Value)
		if err != nil {
			return nil, nil, "", errors.New("invalid_argument")
		}
		if number, ok := sqlInteger(value); ok && column.kind == "int" && (number < -maxSafeInteger || number > maxSafeInteger) {
			return nil, nil, "", errors.New("invalid_argument")
		}
		predicates = append(predicates, "r."+quoteSQL(column.name)+" "+operator+" ?")
		args = append(args, value)
	}
	return predicates, args, digest(encoded), nil
}

func recordListPredicates(plan *RowPlan, request RecordListRequest) ([]string, []any, string, error) {
	predicates, values, hash, err := recordPredicates(plan, request.Filters)
	if err != nil || len(request.AnyFilters) == 0 {
		return predicates, values, hash, err
	}
	count := len(request.Filters)
	if len(request.AnyFilters) > 8 {
		return nil, nil, "", errors.New("invalid_argument")
	}
	alternatives := []string{}
	for _, group := range request.AnyFilters {
		count += len(group)
		if len(group) == 0 || count > 32 {
			return nil, nil, "", errors.New("invalid_argument")
		}
		parts, args, _, err := recordPredicates(plan, group)
		if err != nil {
			return nil, nil, "", err
		}
		alternatives = append(alternatives, "("+strings.Join(parts, " AND ")+")")
		values = append(values, args...)
	}
	encoded, err := contract.MarshalJSON(map[string]any{"filters": request.Filters, "anyFilters": request.AnyFilters})
	if err != nil || len(encoded) > 7168 {
		return nil, nil, "", errors.New("invalid_argument")
	}
	predicates = append(predicates, "("+strings.Join(alternatives, " OR ")+")")
	return predicates, values, digest(encoded), nil
}

type recordListObservation struct {
	proof                      journalValidation
	moduleType, filters, scope string
	dependencies               string
	deleted                    bool
	count, conflictCount       int64
}

func (s *Session) ListRecords(ctx context.Context, request RecordListRequest) (RecordPage, error) {
	if !s.hasTypedRecord(request.TypeKey) {
		return s.listFlexibleRecords(ctx, request)
	}
	plan, err := s.dataRowPlan(request.TypeKey)
	if err != nil {
		return RecordPage{}, err
	}
	limit := request.Limit
	if limit == 0 {
		limit = 50
	}
	if limit < 1 || limit > 200 {
		return RecordPage{}, errors.New("invalid_argument")
	}
	predicates, values, filterHash, err := recordListPredicates(plan, request)
	if err != nil {
		return RecordPage{}, err
	}
	var orderColumn *rowColumn
	if request.OrderBy != "" {
		for i := range plan.columns {
			if plan.columns[i].field == request.OrderBy {
				orderColumn = &plan.columns[i]
				break
			}
		}
		if orderColumn == nil || orderColumn.kind == "bool" || orderColumn.kind == "string" && (plan.spec.fields[request.OrderBy].kind != "text" && plan.spec.fields[request.OrderBy].kind != "reference" || plan.spec.fields[request.OrderBy].max > 512) {
			return RecordPage{}, errors.New("invalid_argument")
		}
	}
	ctx, err = s.PrepareRecordContext(ctx, request.TypeKey)
	if err != nil {
		return RecordPage{}, err
	}
	scope, err := s.recordScope(ctx, plan)
	if err != nil {
		return RecordPage{}, err
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return RecordPage{}, err
	}
	defer tx.Rollback()
	verifyRead, err := r.guardStateRead(ctx, tx)
	if err != nil {
		return RecordPage{}, err
	}
	vector, err := recordQueryVector(ctx, tx, scope.queryDomains(s.owner))
	if err != nil {
		return RecordPage{}, err
	}
	epoch := vector[s.owner]["epoch"].(string)
	revision := vector[s.owner]["revision"].(int64)
	after := recordCursor{Context: r.stateID, Binding: s.cursorContext, Module: s.owner, Type: request.TypeKey, Filters: filterHash, Epoch: epoch, Revision: revision, Limit: limit, Deleted: request.Deleted, Descending: request.Descending, OrderBy: request.OrderBy}
	if scope != nil {
		after.Scope = scope.identity
		encoded, err := contract.MarshalJSON(vector)
		if err != nil {
			return RecordPage{}, err
		}
		after.Dependencies = digest(encoded)
		predicate, args, err := scope.predicate()
		if err != nil {
			return RecordPage{}, err
		}
		predicates = append(predicates, predicate)
		values = append(values, args...)
	}
	var previous *recordCursor
	if request.Cursor != nil {
		if len(*request.Cursor) > 4096 {
			return RecordPage{}, errors.New("invalid_argument")
		}
		encoded, err := base64.URLEncoding.Strict().DecodeString(*request.Cursor)
		var cursor recordCursor
		if err != nil || contract.Decode(encoded, &cursor) != nil || cursor.Context != after.Context || cursor.Binding != after.Binding || cursor.Module != after.Module ||
			cursor.Type != after.Type || cursor.Filters != after.Filters || cursor.Scope != after.Scope || cursor.Limit != after.Limit || cursor.Deleted != after.Deleted || cursor.Descending != after.Descending || cursor.OrderBy != after.OrderBy || !contract.IsID(cursor.ID) || cursor.Created < -maxSQLTime || cursor.Created > maxSQLTime {
			return RecordPage{}, errors.New("invalid_argument")
		}
		if cursor.Epoch != epoch || cursor.Revision != revision || cursor.Dependencies != after.Dependencies {
			return RecordPage{}, ErrConflict
		}
		previous = &cursor
	}
	from, args := s.dataSource(plan)
	deleted := "r.deleted_at IS NULL"
	if request.Deleted {
		deleted = "r.deleted_at IS NOT NULL"
	}
	where := strings.Join(append([]string{deleted}, predicates...), " AND ")
	args = append(args, values...)
	proof, err := r.journalValidationState(ctx, tx)
	if err != nil {
		return RecordPage{}, err
	}
	totals := recordListObservation{proof: proof, moduleType: request.TypeKey, filters: filterHash,
		scope: after.Scope, dependencies: after.Dependencies, deleted: request.Deleted}
	cached := s.recordListTotals
	reuse := cached.proof == proof && cached.moduleType == totals.moduleType && cached.filters == totals.filters &&
		cached.scope == totals.scope && cached.dependencies == totals.dependencies && cached.deleted == totals.deleted
	page := RecordPage{Items: []map[string]any{}, QueryVector: vector}
	if r.conflictCount > 0 {
		fenced := "EXISTS (SELECT 1 FROM sync_entity_clock ce WHERE ce.domain=? AND ce.type=? AND json_array_length(CAST(ce.conflicts AS TEXT))>0 AND ce.entity_id=r." + quoteSQL(sqlField(plan.spec.idKey)) + ")"
		conflictArgs := append(append([]any{}, args...), s.owner, plan.spec.key)
		if !reuse {
			if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM "+from+" WHERE "+where+" AND "+fenced, conflictArgs...).Scan(&totals.conflictCount); err != nil {
				return RecordPage{}, err
			}
		}
		where += " AND NOT " + fenced
		args = conflictArgs
	}
	if reuse {
		totals = cached
	} else {
		if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM "+from+" WHERE "+where, args...).Scan(&totals.count); err != nil {
			return RecordPage{}, err
		}
		s.recordListTotals = totals
	}
	page.TotalCount, page.ConflictCount = totals.count, totals.conflictCount
	comparison, direction := ">", " ASC"
	if request.Descending {
		comparison, direction = "<", " DESC"
	}
	order := "r.created_at" + direction + ",r." + quoteSQL(sqlField(plan.spec.idKey)) + direction
	orderExpression := ""
	if orderColumn != nil {
		orderExpression = "r." + quoteSQL(orderColumn.name)
		if orderColumn.blob {
			orderExpression = "CAST(" + orderExpression + " AS TEXT)"
		}
		order = "(" + orderExpression + " IS NULL) ASC," + orderExpression + direction + "," + order
	}
	if previous != nil {
		tie := "(r.created_at" + comparison + "? OR (r.created_at=? AND r." + quoteSQL(sqlField(plan.spec.idKey)) + comparison + "?))"
		if orderColumn == nil {
			where += " AND " + tie
		} else {
			value, err := orderColumn.decode(previous.SortValue)
			if err != nil {
				return RecordPage{}, errors.New("invalid_argument")
			}
			if bytes, ok := value.([]byte); ok {
				value = string(bytes)
			}
			if value == nil {
				where += " AND " + orderExpression + " IS NULL AND " + tie
			} else {
				where += " AND (" + orderExpression + " IS NULL OR " + orderExpression + comparison + "? OR (" + orderExpression + " IS ? AND " + tie + "))"
				args = append(args, value, value)
			}
		}
		args = append(args, previous.Created, previous.Created, previous.ID)
	}
	args = append(args, limit+1)
	rows, err := tx.QueryContext(ctx, "SELECT r.* FROM "+from+" WHERE "+where+" ORDER BY "+order+" LIMIT ?", args...)
	if err != nil {
		return RecordPage{}, err
	}
	defer rows.Close()
	more := false
	for rows.Next() {
		if len(page.Items) == limit {
			more = true
			break
		}
		columns, pointers := make([]any, len(plan.columns)), make([]any, len(plan.columns))
		for i := range columns {
			pointers[i] = &columns[i]
		}
		if err := rows.Scan(pointers...); err != nil {
			return RecordPage{}, err
		}
		raw := make(map[string]any, len(columns))
		for i, column := range plan.columns {
			raw[column.name] = columns[i]
		}
		row, err := plan.EncodeRow(raw)
		if err != nil {
			return RecordPage{}, errors.Join(ErrIncompatible, err)
		}
		candidate := after
		candidate.Created, _ = sqlInteger(raw["created_at"])
		candidate.ID = row[plan.spec.idKey].(string)
		if orderColumn != nil {
			candidate.SortValue = row[orderColumn.field]
		}
		encodedCursor, err := json.Marshal(candidate)
		if err != nil {
			return RecordPage{}, err
		}
		cursor := base64.URLEncoding.EncodeToString(encodedCursor)
		lastCursor := page.NextCursor
		page.NextCursor = &cursor
		page.Items = append(page.Items, row)
		encoded, err := contract.MarshalJSON(page)
		if err != nil {
			return RecordPage{}, err
		}
		if len(encoded) > maxRecordReplyBytes {
			more = true
			page.Items = page.Items[:len(page.Items)-1]
			page.NextCursor = lastCursor
			if len(page.Items) == 0 {
				return RecordPage{}, ErrBodyTooLarge
			}
			break
		}
		after = candidate
	}
	if err := rows.Err(); err != nil {
		return RecordPage{}, err
	}
	if err := rows.Close(); err != nil {
		return RecordPage{}, err
	}
	if !more {
		page.NextCursor = nil
	}
	if !s.DataReadAllowed() {
		return RecordPage{}, ErrForbidden
	}
	if err := verifyRead(); err != nil {
		return RecordPage{}, err
	}
	if err := s.RecordContextCurrent(ctx); err != nil {
		return RecordPage{}, err
	}
	return page, tx.Commit()
}
