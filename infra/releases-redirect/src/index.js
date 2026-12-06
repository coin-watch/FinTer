// Keep data.coinwat.ch serving the FinTer release bucket.
//
// The zone also has a `*.coinwat.ch/*` route for Mailflare. This Worker gets a
// more specific `data.coinwat.ch/*` route, so published download and metadata
// URLs keep working while the bucket is served by Backblaze B2.
const B2_ORIGIN = "https://f003.backblazeb2.com/file/coinwatch";
const PATH_PATTERN = /^\/(?:alpha|beta|latest|releases)\/[A-Za-z0-9._/-]+$/;

export default {
	async fetch(request) {
		if (request.method !== "GET" && request.method !== "HEAD") {
			return new Response("Method Not Allowed", {
				status: 405,
				headers: { allow: "GET, HEAD" }
			});
		}

		const url = new URL(request.url);
		if (!PATH_PATTERN.test(url.pathname)) {
			return new Response("Not Found", { status: 404 });
		}

		const target = new URL(B2_ORIGIN + url.pathname);
		// URL normalisation would turn `/alpha/../secret` into `/file/secret`.
		if (!target.pathname.startsWith("/file/coinwatch/")) {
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
