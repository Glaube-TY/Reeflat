package app.reeflat.mobile;

import java.util.ArrayDeque;
import java.util.concurrent.Callable;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import java.util.function.BiConsumer;

final class ReeflatHostCoordinator<T> {
    enum Phase { IDLE, OPENING, ACTIVE, CLOSING, CLOSE_UNCONFIRMED }
    interface Release<T> { void close(T host) throws Exception; }

    private final Executor lifecycle = Executors.newSingleThreadExecutor(job -> {
        Thread thread = new Thread(job, "ReeflatHost");
        thread.setDaemon(true);
        return thread;
    });
    private final ArrayDeque<Lease> waiting = new ArrayDeque<>();
    private final BiConsumer<Long, String> trace;
    private Phase phase = Phase.IDLE;
    private Lease owner;
    private Lease handoff;

    synchronized boolean paused() {
        return handoff != null;
    }

    synchronized boolean resumeAfterUpdate(boolean unchanged) {
        if (!unchanged || handoff == null || phase != Phase.IDLE || !handoff.closed.getNow(false)) return false;
        handoff = null;
        return true;
    }
    private long sequence;

    ReeflatHostCoordinator(BiConsumer<Long, String> trace) {
        this.trace = trace;
    }

    final class Lease {
        final CompletableFuture<T> ready = new CompletableFuture<>();
        private final long generation;
        private final Callable<T> open;
        private final Release<T> release;
        private boolean retired;
        private final CompletableFuture<Boolean> closed = new CompletableFuture<>();

        String prepareInstallation(boolean permissionRequired, Callable<String> prepare, Runnable releaseGate, Runnable pause) {
            if (permissionRequired) return "permission";
            try {
                String failure = prepare.call();
                if (!failure.isEmpty()) {
                    releaseGate.run();
                    return failure;
                }
                pause.run();
            } catch (Exception failure) {
                releaseGate.run();
                return "update_drain_timeout";
            }
            try {
                return retireAndWait().get(50, java.util.concurrent.TimeUnit.SECONDS) ? "" : "update_shutdown_failed";
            } catch (Exception failure) {
                return "update_shutdown_failed";
            }
        }

        CompletableFuture<Boolean> retireAndWait() {
            synchronized (ReeflatHostCoordinator.this) {
                if (handoff != null || owner != this || retired || phase != Phase.ACTIVE || !waiting.isEmpty()) {
                    return CompletableFuture.completedFuture(false);
                }
                handoff = this;
                retire();
                return closed;
            }
        }
        private T host;

        private Lease(Callable<T> open, Release<T> release) {
            generation = ++sequence;
            this.open = open;
            this.release = release;
        }

        String state() {
            synchronized (ReeflatHostCoordinator.this) {
                if (phase == Phase.CLOSE_UNCONFIRMED) return phase.name();
                if (owner == this) return phase.name();
                if (waiting.contains(this)) return phase == Phase.CLOSING ? "CLOSING" : "WAITING";
                return "FAILED";
            }
        }

        void retire() {
            boolean close;
            synchronized (ReeflatHostCoordinator.this) {
                if (retired) return;
                retired = true;
                waiting.remove(this);
                close = owner == this && phase == Phase.ACTIVE;
                if (close) phase = Phase.CLOSING;
            }
            trace.accept(generation, "RETIRED");
            if (close) lifecycle.execute(() -> shutdown(this));
            ready.cancel(false);
        }
    }

    Lease acquire(Callable<T> open, Release<T> release) {
        Lease lease;
        boolean blocked;
        synchronized (this) {
            lease = new Lease(open, release);
            blocked = phase == Phase.CLOSE_UNCONFIRMED || handoff != null;
            if (!blocked) waiting.addLast(lease);
        }
        trace.accept(lease.generation, "REQUESTED");
        if (blocked) reject(lease);
        else lifecycle.execute(this::advance);
        return lease;
    }

    private void advance() {
        Lease lease;
        synchronized (this) {
            if (handoff != null || phase != Phase.IDLE || waiting.isEmpty()) return;
            owner = lease = waiting.removeFirst();
            phase = Phase.OPENING;
        }
        trace.accept(lease.generation, "OPENING");
        try {
            lease.host = lease.open.call();
        } catch (Exception error) {
            synchronized (this) {
                owner = null;
                phase = Phase.IDLE;
            }
            trace.accept(lease.generation, "FAILED");
            lease.ready.completeExceptionally(error);
            lifecycle.execute(this::advance);
            return;
        }
        boolean retireOnOpen;
        synchronized (this) {
            retireOnOpen = lease.retired;
            phase = retireOnOpen ? Phase.CLOSING : Phase.ACTIVE;
        }
        if (retireOnOpen) shutdown(lease);
        else {
            trace.accept(lease.generation, "ACTIVE");
            lease.ready.complete(lease.host);
        }
    }

    private void shutdown(Lease lease) {
        trace.accept(lease.generation, "CLOSING");
        try {
            lease.release.close(lease.host);
        } catch (Exception error) {
            ArrayDeque<Lease> blocked;
            synchronized (this) {
                owner = null;
                phase = Phase.CLOSE_UNCONFIRMED;
                blocked = new ArrayDeque<>(waiting);
                waiting.clear();
            }
            trace.accept(lease.generation, "CLOSE_UNCONFIRMED");
            lease.closed.complete(false);
            blocked.forEach(this::reject);
            return;
        }
        synchronized (this) {
            owner = null;
            phase = Phase.IDLE;
        }
        trace.accept(lease.generation, "CLOSED");
        lease.closed.complete(true);
        advance();
    }

    private void reject(Lease lease) {
        lease.ready.completeExceptionally(new IllegalStateException("workspace_close_unconfirmed"));
    }
}
