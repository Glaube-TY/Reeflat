package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (r *Root) initializeDeviceIdentity(now int64) error {
	if identity := r.joinIdentity; identity != nil {
		_, err := r.db["core"].Exec("INSERT INTO local_device_identity(singleton_key,data_space_id,device_id,created_at) VALUES('local',?,?,?)", identity.SpaceID, identity.DeviceID, now)
		return err
	}
	space, err := contract.NewID()
	if err != nil {
		return err
	}
	device, err := contract.NewID()
	if err != nil {
		return err
	}
	_, err = r.db["core"].Exec("INSERT INTO local_device_identity(singleton_key,data_space_id,device_id,created_at) VALUES('local',?,?,?)", space, device, now)
	return err
}

func (r *Root) readDeviceIdentity(db *sql.DB) error {
	var space, device string
	var stamp int64
	if err := db.QueryRow("SELECT data_space_id,device_id,created_at FROM local_device_identity WHERE singleton_key='local'").Scan(&space, &device, &stamp); err != nil {
		return errors.Join(ErrIncompatible, err)
	}
	if !contract.IsID(space) || !contract.IsID(device) || space == device || space == r.coreID || device == r.coreID || stamp < 0 || stamp > maxSQLTime {
		return ErrIncompatible
	}
	r.spaceID, r.localDeviceID = space, device
	_, err := r.readLocalSyncMaterial(context.Background(), db)
	return err
}

func (r *Root) beginSharedWrite(ctx context.Context) error { return r.lockSharedWrites(ctx) }

func (r *Root) commitSharedState(tx *sql.Tx) error {
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}

func (r *Root) lockSharedWrites(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	r.sharedWrites.Lock()
	if err := ctx.Err(); err != nil {
		r.sharedWrites.Unlock()
		return err
	}
	if r.closed.Load() {
		r.sharedWrites.Unlock()
		return ErrForbidden
	}
	return nil
}

func (r *Root) RequireRuntime() error {
	if r.closed.Load() {
		return ErrForbidden
	}
	return nil
}
