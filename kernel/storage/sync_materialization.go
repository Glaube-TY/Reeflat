package storage

import (
	"context"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type presentationJob struct {
	work    *fileMaterialization
	target  fileControl
	content []byte
}

type presentationGroup struct {
	revision uint64
	initial  projectionBatch
	files    []presentationJob
	parents  map[string]*directoryPin
	paths    map[string]bool
	changes  []projectionChange
}

func (g *presentationGroup) close() error {
	var err error
	for _, job := range g.files {
		if job.work.syncedStage != nil {
			err = errors.Join(err, job.work.syncedStage.close())
		}
		err = errors.Join(err, job.work.directory.close())
	}
	return err
}

func (g *presentationGroup) guard(ctx context.Context, r *Root) error {
	if r.closed.Load() || r.coreRevision.Load() != g.revision {
		return ErrForbidden
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	for _, name := range []string{"core", "runtime"} {
		if err := r.checkPinnedStore(ctx, name); err != nil {
			return err
		}
	}
	if r.coreRevision.Load() != g.revision {
		return ErrForbidden
	}
	var previous *directoryPin
	for _, job := range g.files {
		if err := job.work.check(); err != nil {
			return err
		}
		parent := job.work.directory
		if err := parent.verifyAlongside(previous); err != nil {
			return err
		}
		previous = parent
	}
	return nil
}

func (g *presentationGroup) flushStages(ctx context.Context, r *Root) error {
	if err := pinnedSync(ctx, "file.batch", func() error {
		for _, job := range g.files {
			if err := job.work.session.checkAdmission(); err != nil {
				return err
			}
			if err := syncv1.Timed(ctx, "file.sync", job.work.syncedStage.synchronize); err != nil {
				return err
			}
		}
		return nil
	}); err != nil {
		return err
	}
	if err := g.guard(ctx, r); err != nil {
		return err
	}
	for _, job := range g.files {
		if err := job.work.syncedStage.verify(); err != nil {
			return err
		}
	}
	for _, job := range g.files {
		w := job.work
		staged := w.syncedStage
		w.syncedStage = nil
		var err error
		if staged.created {
			err = w.promoteStage(&job.target, staged)
		}
		if w.syncedStage == nil {
			err = errors.Join(err, staged.close())
		}
		if err != nil {
			return err
		}
	}
	return nil
}

func (g *presentationGroup) barrier(ctx context.Context, r *Root, checkpoint string) error {
	if len(g.parents) == 0 && len(g.changes) == 0 {
		return r.fileWriteCheckpoint(ctx, checkpoint)
	}
	if len(g.parents) == 0 {
		if err := g.guard(ctx, r); err != nil {
			return err
		}
	}
	for _, parent := range g.parents {
		if err := pinnedSync(ctx, "directory.sync", parent.synchronize); err != nil {
			return err
		}
		if err := g.guard(ctx, r); err != nil {
			return err
		}
	}
	clear(g.parents)
	if err := r.saveProjections(ctx, g.changes); err != nil {
		return err
	}
	g.changes = nil
	return r.fileWriteCheckpoint(ctx, checkpoint)
}

func (g *presentationGroup) publish(ctx context.Context, r *Root) error {
	if len(g.files) == 0 {
		return nil
	}
	g.revision = r.coreRevision.Load()
	if err := g.barrier(ctx, r, "sync-preparing"); err != nil {
		return err
	}
	for _, job := range g.files {
		if err := job.work.current(job.target); err != nil {
			return err
		}
		if err := job.work.stageBytes(&job.target, job.content); err != nil {
			return err
		}
	}
	if err := g.flushStages(ctx, r); err != nil {
		return err
	}
	if err := g.barrier(ctx, r, "sync-staging"); err != nil {
		return err
	}
	for _, job := range g.files {
		if err := job.work.backupStage(); err != nil {
			return err
		}
	}
	if err := g.barrier(ctx, r, "sync-backup"); err != nil {
		return err
	}
	for _, job := range g.files {
		if err := job.work.switchStage(); err != nil {
			return err
		}
		if err := r.fileWriteCheckpoint(ctx, "sync-visible"); err != nil {
			return err
		}
	}
	if err := g.barrier(ctx, r, "sync-published"); err != nil {
		return err
	}
	for _, job := range g.files {
		if err := job.work.readyStage(); err != nil {
			return err
		}
	}
	if err := g.barrier(ctx, r, "sync-ready"); err != nil {
		return err
	}
	final := make(projectionBatch, len(g.files))
	for _, job := range g.files {
		final[projectionKey{job.work.session.owner, job.target.FileID}] = nil
	}
	if err := r.readProjections(ctx, final); err != nil {
		return err
	}
	if err := g.guard(ctx, r); err != nil {
		return err
	}
	for _, job := range g.files {
		w := job.work
		if err := w.current(job.target); err != nil {
			return err
		}
		projection, err := w.session.checkedProjection(final[projectionKey{w.session.owner, job.target.FileID}])
		if err != nil {
			return err
		}
		if projection == nil || projection.phase != "ready" || !sameFileControl(projection.baseline, &job.target) {
			return ErrConflict
		}
		if present, err := w.present(&job.target); err != nil || !present {
			return errors.Join(ErrExternal, err)
		}
	}
	syncv1.Count(ctx, "publication.groups", 1)
	syncv1.Count(ctx, "publication.files", len(g.files))
	if len(g.files) > 1 {
		syncv1.Count(ctx, "publication.grouped", len(g.files))
	}
	return nil
}
