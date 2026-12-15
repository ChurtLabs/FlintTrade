"""Background download-job manager for historical OHLCV downloads.

The terminal needs a non-blocking "download everything" experience with a live
progress bar, a time-remaining (ETA) estimate, and a safety monitor that refuses
to start when the disk is nearly full. The underlying
:class:`~flinttrade_historical.historify.HistorifyDownloader` already persists
bars and reports ``(completed, total)`` progress — this manager runs it on a
background thread, tracks progress/ETA, and exposes pollable job status so a
Flask route can start a job and return immediately.

The manager is deliberately decoupled from the downloader: ``start()`` takes a
``runner`` coroutine factory, so it can be unit-tested with a fake runner and
re-used for any progress-reporting async download.

Job ids, progress and ETA, the disk-space checks and their messages, and the
state counts are worked out by the Rust core (``flinttrade_core::history::jobs``
through ``flinttrade_native``); the threads, the event loop, the clock and the
disk-usage syscall stay here.
"""

from __future__ import annotations

import asyncio
import logging
import math
import shutil
import threading
import time
from collections.abc import Awaitable, Callable
from dataclasses import asdict, dataclass
from typing import Any
from uuid import uuid4, uuid5

import flinttrade_native as native

logger = logging.getLogger("flinttrade.historical.historify_jobs")

# Progress callback: called with (completed, total).
ProgressCallback = Callable[[int, int], None]
# Runner factory: given a progress callback, returns the awaitable that performs
# the download and reports progress through it.
RunnerFactory = Callable[[ProgressCallback], Awaitable[Any]]

STATUS_QUEUED = "queued"
STATUS_RUNNING = "running"
STATUS_DONE = "done"
STATUS_ERROR = "error"
STATUS_REFUSED = "refused"
STATUS_ABORTED = "aborted"  # disk filled mid-run; stopped to protect the disk


class _DiskAbort(Exception):
    """Raised from the progress callback to stop a run when the disk fills."""


@dataclass
class DownloadJob:
    """Snapshot of a single download job's state."""

    job_id: str
    status: str
    total: int
    completed: int = 0
    started_at: float | None = None
    updated_at: float | None = None
    eta_seconds: float | None = None
    free_disk_mb: float | None = None
    error: str | None = None
    message: str = ""
    # Filesystem path being written to — kept so the disk-safety check can be
    # re-run mid-flight (not only at start).
    storage_path: str | None = None

    @property
    def progress_pct(self) -> float:
        return native.historify_progress_pct(self.completed, self.total)

    def to_dict(self) -> dict[str, Any]:
        d = asdict(self)
        d["progress_pct"] = self.progress_pct
        return d


class HistorifyJobManager:
    """Runs progress-reporting async downloads as background jobs.

    Args:
        min_free_disk_mb: Refuse to start a job when free disk is below this.
        clock: Monotonic clock (injectable for tests).
        recheck_every: Re-run the disk-safety check every N completed items
            during the run (0 disables mid-run re-checks). ``shutil.disk_usage``
            is one cheap syscall, so this keeps latency tight.
    """

    def __init__(
        self,
        min_free_disk_mb: float = 500.0,
        clock: Callable[[], float] = time.monotonic,
        recheck_every: int = 200,
    ) -> None:
        self.failure_sink: Callable[[str], None] | None = None
        self._incident_namespace = uuid4()
        self._jobs: dict[str, DownloadJob] = {}
        self._lock = threading.Lock()
        self._counter = 0
        self._min_free_disk_mb = min_free_disk_mb
        self._clock = clock
        self._recheck_every = recheck_every
        self._accepting = True
        self._threads: dict[str, threading.Thread] = {}

    # ------------------------------------------------------------------
    # Safety
    # ------------------------------------------------------------------

    def check_disk_safety(self, path: str) -> tuple[bool, float]:
        """Return ``(ok, free_mb)`` for the filesystem holding ``path``."""
        try:
            usage = shutil.disk_usage(path)
        except OSError as exc:  # pragma: no cover - defensive
            logger.warning("Disk safety check failed for %s: %s", path, exc)
            return True, -1.0  # do not block on an unreadable path
        return native.historify_disk_check(usage.free, self._min_free_disk_mb)

    # ------------------------------------------------------------------
    # Job lifecycle
    # ------------------------------------------------------------------

    def _next_id(self) -> str:
        self._counter += 1
        return native.historify_job_id(self._counter)

    def start(
        self,
        *,
        total: int,
        runner: RunnerFactory,
        storage_path: str,
    ) -> DownloadJob:
        """Start a background download job and return its initial snapshot.

        Refuses (status ``refused``) when the disk safety check fails, so the
        caller can surface a clear message instead of filling the disk.
        """
        with self._lock:
            job_id = self._next_id()
            if not self._accepting:
                job = DownloadJob(
                    job_id=job_id,
                    status=STATUS_REFUSED,
                    total=total,
                    error="historical_owner_retired",
                    message="Historical download owner is shutting down",
                )
                self._jobs[job_id] = job
                return job
            ok, free_mb = self.check_disk_safety(storage_path)
            status, free_disk_mb, message = native.historify_admit(ok, free_mb, self._min_free_disk_mb)
            if status == STATUS_REFUSED:
                job = DownloadJob(
                    job_id=job_id,
                    status=STATUS_REFUSED,
                    total=total,
                    free_disk_mb=free_disk_mb,
                    message=message,
                )
                self._jobs[job_id] = job
                return job

            job = DownloadJob(
                job_id=job_id,
                status=STATUS_QUEUED,
                total=total,
                started_at=self._clock(),
                updated_at=self._clock(),
                free_disk_mb=free_disk_mb,
                message=message,
                storage_path=storage_path,
            )
            self._jobs[job_id] = job

            # Publish and start under the same lock as close's admission fence.
            # A close cannot miss a registered-but-not-yet-started thread.
            thread = threading.Thread(
                target=self._run,
                args=(job_id, runner),
                name=f"historify-{job_id}",
                daemon=True,
            )
            self._threads[job_id] = thread
            try:
                thread.start()
            except RuntimeError:
                self._threads.pop(job_id)
                job.status, job.error, job.message = STATUS_ERROR, "worker_start_failed", "Worker could not start"
                raise
        return self.get(job_id) or job

    def close(self, *, timeout: float = 5.0) -> bool:
        """Seal admission and join actual workers without cancelling their I/O.

        False retains live handles for explicit retry. A cancelled async wait
        would not prove that its underlying source worker released storage.
        """
        if type(timeout) not in {int, float} or not math.isfinite(timeout) or timeout < 0:
            raise ValueError("Finite nonnegative historical close timeout required")
        deadline = time.monotonic() + timeout
        with self._lock:
            self._accepting = False
            workers = tuple(self._threads.items())
        for _, thread in workers:
            if thread is threading.current_thread():
                return False
            thread.join(timeout=max(0.0, deadline - time.monotonic()))
        with self._lock:
            for job_id, thread in workers:
                if not thread.is_alive() and self._threads.get(job_id) is thread:
                    self._threads.pop(job_id)
            return not self._threads

    def _run(self, job_id: str, runner: RunnerFactory) -> None:
        self._update(job_id, status=STATUS_RUNNING, message="Downloading…")

        def on_progress(completed: int, total: int) -> None:
            self._record_progress(job_id, completed, total)

        try:
            asyncio.run(runner(on_progress))
            self._update(job_id, status=STATUS_DONE, message="Complete")
        except _DiskAbort:
            # Status was already set to ABORTED in the progress callback; the
            # runner stopped because the disk filled mid-run. Not an error.
            logger.warning("Download job %s aborted: disk safety breached mid-run", job_id)
        except Exception as exc:  # noqa: BLE001 - surface any failure to the job
            logger.exception("Download job %s failed", job_id)
            self._update(job_id, status=STATUS_ERROR, error=str(exc), message="Failed")
            if self.failure_sink is not None:
                # job-N is process-local; include this actual manager incarnation.
                self.failure_sink(str(uuid5(self._incident_namespace, job_id)))

    # ------------------------------------------------------------------
    # State updates / reads
    # ------------------------------------------------------------------

    def _record_progress(self, job_id: str, completed: int, total: int) -> None:
        now = self._clock()
        recheck_path: str | None = None
        with self._lock:
            job = self._jobs.get(job_id)
            if job is None:
                return
            job.completed = completed
            # ETA from the average rate since start, and whether this tick
            # re-checks the disk, decided under the lock.
            new_total, eta, eta_seconds, recheck = native.historify_tick(
                job.started_at, now, completed, total, self._recheck_every
            )
            if new_total is not None:
                job.total = total
            job.updated_at = now
            if eta == "zero_rate":
                raise ZeroDivisionError("division by zero")
            if eta == "seconds":
                job.eta_seconds = eta_seconds
            if recheck:
                recheck_path = job.storage_path

        # The disk check (a syscall) runs OUTSIDE the lock. A long backfill that
        # passed the start-time threshold can still fill the disk; abort the run
        # rather than exhaust it.
        if recheck_path is not None:
            ok, free_mb = self.check_disk_safety(recheck_path)
            if not ok:
                free_disk_mb, message = native.historify_abort(free_mb, self._min_free_disk_mb)
                self._update(job_id, status=STATUS_ABORTED, free_disk_mb=free_disk_mb, message=message)
                raise _DiskAbort(job_id)

    def _update(self, job_id: str, **fields: Any) -> None:
        with self._lock:
            job = self._jobs.get(job_id)
            if job is None:
                return
            for key, value in fields.items():
                setattr(job, key, value)
            job.updated_at = self._clock()

    def get(self, job_id: str) -> DownloadJob | None:
        with self._lock:
            job = self._jobs.get(job_id)
            return None if job is None else DownloadJob(**asdict(job))

    def list_jobs(self) -> list[DownloadJob]:
        with self._lock:
            return [DownloadJob(**asdict(j)) for j in self._jobs.values()]

    def diagnostic_observation(self) -> dict[str, Any]:
        """Observe this process's actual registered workers, never their paths."""
        from datetime import UTC, datetime

        with self._lock:
            active = sum(thread.is_alive() for thread in self._threads.values())
            counts = dict(native.historify_state_counts([job.status for job in self._jobs.values()]))
        return {
            "status": "available",
            "source": "historify_job_manager",
            "observed_at": datetime.now(UTC).isoformat(),
            "measurement": "registered_worker_liveness",
            "freshness": "observed",
            "active": active,
            "states": counts,
            "coverage": "this_process_registered_history_downloads",
            "historical_census": "unknown",
        }
