package dev.exact.core;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Deterministic JVM regression test for {@link ExactDelivery}:
 * 1. Atomic close claims the handle exactly once under multi-threaded contention.
 * 2. {@link ExactDelivery#copyBoundedBlob} preserves primary oversize and read {@link IOException}s
 *    when {@code out.close()} also throws, attaching the close error as suppressed.
 */
public final class ExactDeliveryTest {
    public static void main(String[] args) throws Exception {
        testConcurrentClaimCloseIsAtomicAndIdempotent();
        testCopyBoundedBlobPreservesPrimaryOversizeAndReadExceptions();
        System.out.println("ExactDeliveryTest: all 2 suites passed");
    }

    private static void testConcurrentClaimCloseIsAtomicAndIdempotent() throws Exception {
        final int threads = 8;
        final int rounds = 200;
        for (int round = 0; round < rounds; round++) {
            final AtomicLong slot = new AtomicLong(0x1234L + round);
            final CountDownLatch ready = new CountDownLatch(threads);
            final CountDownLatch go = new CountDownLatch(1);
            final AtomicInteger claims = new AtomicInteger(0);
            Thread[] workers = new Thread[threads];
            for (int i = 0; i < threads; i++) {
                workers[i] = new Thread(() -> {
                    ready.countDown();
                    try {
                        go.await(5, TimeUnit.SECONDS);
                    } catch (InterruptedException ignored) {
                    }
                    if (ExactDelivery.claimClose(slot)) {
                        claims.incrementAndGet();
                    }
                });
                workers[i].start();
            }
            check(ready.await(5, TimeUnit.SECONDS), "workers did not reach barrier");
            go.countDown();
            for (Thread worker : workers) {
                worker.join(5000);
                check(!worker.isAlive(), "worker did not exit");
            }
            check(claims.get() == 1, "expected exactly 1 close winner, got " + claims.get());
            check(slot.get() == 0L, "handle slot must be zero after close");
            check(!ExactDelivery.claimClose(slot), "subsequent close must be idempotent no-op");
        }
    }

    private static void testCopyBoundedBlobPreservesPrimaryOversizeAndReadExceptions() {
        // 1. Oversize primary IOException must NOT be masked when sink.close() also throws (ENOSPC).
        OutputStream throwingCloseSink = new OutputStream() {
            @Override
            public void write(int b) {}

            @Override
            public void write(byte[] b, int off, int len) {}

            @Override
            public void close() throws IOException {
                throw new IOException("ENOSPC on close");
            }
        };
        try {
            ExactDelivery.copyBoundedBlob(
                    "deadbeef",
                    4L,
                    new ByteArrayInputStream(new byte[] {1, 2, 3, 4, 5, 6}),
                    throwingCloseSink);
            throw new AssertionError("expected oversize IOException");
        } catch (IOException primary) {
            check(
                    primary.getMessage().contains("exceeds its signed 4 bytes"),
                    "primary oversize exception was masked: " + primary);
            Throwable[] suppressed = primary.getSuppressed();
            check(suppressed.length == 1, "expected 1 suppressed close exception, got " + suppressed.length);
            check(
                    suppressed[0].getMessage().contains("ENOSPC on close"),
                    "suppressed exception should record close failure: " + suppressed[0]);
        }

        // 2. Input read IOException must NOT be masked when sink.close() also throws (EIO).
        InputStream failingInput = new InputStream() {
            @Override
            public int read() throws IOException {
                throw new IOException("upstream socket reset");
            }

            @Override
            public int read(byte[] b, int off, int len) throws IOException {
                throw new IOException("upstream socket reset");
            }
        };
        OutputStream throwingEioSink = new OutputStream() {
            @Override
            public void write(int b) {}

            @Override
            public void close() throws IOException {
                throw new IOException("EIO on close");
            }
        };
        try {
            ExactDelivery.copyBoundedBlob("cafebabe", 16L, failingInput, throwingEioSink);
            throw new AssertionError("expected read IOException");
        } catch (IOException primary) {
            check(
                    primary.getMessage().contains("upstream socket reset"),
                    "primary read exception was masked: " + primary);
            Throwable[] suppressed = primary.getSuppressed();
            check(suppressed.length == 1, "expected 1 suppressed close exception, got " + suppressed.length);
            check(
                    suppressed[0].getMessage().contains("EIO on close"),
                    "suppressed exception should record EIO on close: " + suppressed[0]);
        }

        // 3. Normal exact-length copy succeeds and closes sink.
        final AtomicInteger closed = new AtomicInteger(0);
        ByteArrayOutputStream okSink = new ByteArrayOutputStream() {
            @Override
            public void close() throws IOException {
                closed.incrementAndGet();
                super.close();
            }
        };
        try {
            ExactDelivery.copyBoundedBlob("abc", 4L, new ByteArrayInputStream(new byte[] {9, 8, 7, 6}), okSink);
        } catch (IOException unexpected) {
            throw new AssertionError("valid copy failed", unexpected);
        }
        check(closed.get() == 1, "valid copy must close sink once");
        check(okSink.size() == 4, "valid copy must write all 4 bytes");
    }

    private static void check(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }
}
