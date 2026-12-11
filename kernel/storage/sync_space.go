package storage

import "github.com/Glaube-TY/Reeflat/kernel/account"

func (r *Root) AllowsSyncAccountOrigin(origin string) bool {
	normalized, err := account.NormalizeOrigin(origin)
	return err == nil && normalized == origin
}
