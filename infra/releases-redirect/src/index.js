// Keep data.coinwat.ch serving the FinTer release bucket.
//
// The zone also has a `*.coinwat.ch/*` route for Mailflare. This Worker gets a
// more specific `data.coinwat.ch/*` route, so published download and metadata
// URLs keep working while the bucket is served by Backblaze B2.
//
// A zone URL Rewrite may already prefix requests with `/file/coinwatch` (the
// B2 download path) before this Worker runs. Accept both forms so the route
// keeps working if that rewrite is removed later.
const B2_ORIGIN = "https://f003.backblazeb2.com";
const B2_PREFIX = "/file/coinwatch";
const PATH_PATTERN = /^\/(?:alpha|beta|latest|releases)\/[A-Za-z0-9._/-]+$/;

function releasePath(pathname) {
	const path = pathname.startsWith(`${B2_PREFIX}/`)
		? pathname.slice(B2_PREFIX.length)
		: pathname;
	return PATH_PATTERN.test(path) ? path : null;
}

export default {
	async fetch(request) {
		if (request.method !== "GET" && request.method !== "HEAD") {
			return new Response("Method Not Allowed", {
				status: 405,
				headers: { allow: "GET, HEAD" }
			});
		}

		const url = new URL(request.url);
		const path = releasePath(url.pathname);
		if (!path) {
			return new Response("Not Found", { status: 404 });
		}

		const target = new URL(`${B2_ORIGIN}${B2_PREFIX}${path}`);
		if (!target.pathname.startsWith(`${B2_PREFIX}/`)) {
			return new Response("Not Found", { status: 404 });
		}
		target.search = url.search;

		return new Response(null, {
			status: 302,
			headers: {
				location: target.toString(),
				"cache-control": "no-store"
			}
		});
	}
};
