# A single video adds a full scene walk to Android frame updates

**Open · P2 · Android video**

Reviewed at `c8fd61b7eb`. LLP 1184 covers incomplete dirty propagation and repeated work.

**Verification** Traced video synchronization from the frame and gesture callbacks.

Place one video next to a large, unrelated subtree, then move or update a node in that subtree. Each applied scene frame calls `videoHost.sync()`. With any video spec present, sync clears the paint order and visits every child of every visible root to rediscover the video. Increasing the number of unrelated visible leaves increases the per-frame UI-thread cost even if the video, its ancestors and its order stay fixed.

The host already records which nodes are video ancestors. Use that information to prune unrelated branches or invalidate the cached video order when membership or order changes. Count visited nodes during an unrelated update with one video and a growing sibling subtree. [Local scroll](../android/hybrid/app/src/main/java/exact/android/ExactActivity.kt#L396) · [Frame update](../android/hybrid/app/src/main/java/exact/android/ExactActivity.kt#L1090) · [Order rebuild](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L170) · [Traversal](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L322)
