# Recipe: fetch with loading, error and retry

Declare the endpoint and its response in `app.contract`. Point the URL at a
feed service that returns the requested account and its post titles, for
example `{"owner":"default","posts":["First post"]}`. In this example the
titles are unique within an account.

```contract
type Feed = {
  owner: string,
  posts: string[],
}

source loadFeed(owner: string) -> Feed:
  url "https://feed.example/accounts/{owner}/feed"

component App:
  state account = "default"
  resource feed = loadFeed(account) as shape Feed else empty()
  action switchAccount:
    account = account == "default" ? "second" : "default"
  action reload:
    refresh feed
  view:
    column:
      button press=switchAccount testId="switch":
        text "Switch account"
      button press=reload testId="refresh":
        text "Refresh"
      if pending(feed):
        progress aria-label="Loading" testId="loading"
      if failed(feed):
        text "Couldn't load the feed." testId="error"
        button press=reload testId="retry":
          text "Try Again"
      if feed.owner == account:
        if feed.posts.length == 0 && !failed(feed):
          text "No posts yet." testId="empty"
        for p, i in feed.posts key=p:
          text p testId=`post-${i}`
```

Use a nonempty account ID. The placeholder from `empty()` has an empty
owner, so a new account shows no posts until its own reply arrives. A failed
refresh keeps the current account’s rows visible alongside Retry. A valid
reply with an empty list clears them. A missing field or the wrong field type
puts the feed in its failure state.

For private data, gate retained answers by the authorized principal and
authentication generation. That distinction matters when a reader signs out
and back into the same account while a request is in flight.
