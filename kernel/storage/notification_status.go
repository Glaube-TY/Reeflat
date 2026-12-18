package storage

import (
	"context"
)

func (s *Session) NotificationStatus(ctx context.Context, policy NotificationPolicy, native bool) (map[string]any, error) {
	if s.recordDeclaration == nil || len(s.recordDeclaration.NotificationSources) == 0 || s.selection == nil || s.Current() != nil {
		return nil, ErrForbidden
	}
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := requireOpenStore(r.db["runtime"]); err != nil {
		return nil, err
	}
	rows, err := r.db["runtime"].QueryContext(ctx, "SELECT CASE WHEN read_at IS NOT NULL OR cleared_at IS NOT NULL THEN 'dismissed' ELSE delivery_state END,count(*) FROM notification_jobs WHERE installation_id=? AND module_key=? GROUP BY 1", s.installation, s.owner)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	counts := map[string]int{}
	for rows.Next() {
		var state string
		var count int
		if err := rows.Scan(&state, &count); err != nil {
			return nil, err
		}
		counts[state] = count
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if err := s.Current(); err != nil {
		return nil, err
	}
	configuration := "ready"
	if policy.Version == 0 {
		configuration = "unreadable"
	}
	return map[string]any{"enabled": policy.Enabled, "supported": native, "mode": "while-running", "configurationState": configuration, "counts": counts}, nil
}
