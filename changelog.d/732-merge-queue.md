Add `scripts/merge-queue.sh`, which merges `approved` pull requests whose hosted CI passed, or which change only documentation, and labels the rest `ci-failed` with the reason (#732).
