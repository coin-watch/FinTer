# Releases redirect

`data.coinwat.ch` is the public origin baked into FinTer update checks and
CoinWatch download links. The release files live in the Backblaze B2 bucket
`coinwatch` (cluster `f003`).

The zone also has a `*.coinwat.ch/*` Worker route for Mailflare. That route
catches every subdomain without a more specific route, including
`data.coinwat.ch`, which makes published files return the Mailflare 404 page.
This Worker owns a specific `data.coinwat.ch/*` route and redirects release
paths to the bucket's public B2 URL.

The zone also rewrites `data.coinwat.ch` paths to `/file/coinwatch/...` before
this Worker runs. The Worker accepts both the rewritten and the unprefixed
form, so it keeps working if that rewrite is removed.

Deploy from this directory:

```bash
npx wrangler deploy
```

Verify after deploying:

```bash
curl -sSI https://data.coinwat.ch/alpha/version.json
curl -sS https://data.coinwat.ch/alpha/version.json | head
```

The first request must return `302` with a `location` on
`f003.backblazeb2.com`; the second must return the release metadata JSON. If the
redirect does not run, check that the `data.coinwat.ch/*` route exists and is
more specific than `*.coinwat.ch/*`.
