<?php
// The PHP baseline's metrics, written when its server has stopped, as the other services write theirs when they
// stop (FORTIS_METRICS_FILE, the Fortis host's mechanism, X-908): crud_bench.py runs this with the server's
// environment and PHP_FLAGS, outside any timed phase. It writes the registry the server's requests shared (crud.php's
// `Metrics`) as the host's exposition to FORTIS_METRICS_FILE, then removes the shared-memory segment and its
// semaphore. A server that kept nothing leaves an empty registry, whose counts the apparatus then refuses.
declare(strict_types=1);

require __DIR__ . '/crud.php';

$file = getenv('FORTIS_METRICS_FILE');
if ($file === false || $file === '') {
    fwrite(STDERR, "metrics.php: FORTIS_METRICS_FILE is not set\n");
    exit(2);
}
$key = shared_key($file);
$sem = sem_get($key, 1, 0600, false);
$shm = shm_attach($key, SHARED_BYTES, 0600);
sem_acquire($sem);
$registry = shm_has_var($shm, 1) ? shm_get_var($shm, 1) : [];
shm_remove($shm);
sem_release($sem);
sem_remove($sem);
exit(file_put_contents($file, Metrics::exposition($registry)) === false ? 1 : 0);
