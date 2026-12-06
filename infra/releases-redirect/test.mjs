import assert from "node:assert/strict";
import test from "node:test";

import worker from "./src/index.js";

const request = (path, method = "GET") =>
	worker.fetch(new Request(`https://data.coinwat.ch${path}`, { method }));

test("redirects release files to the B2 bucket", async () => {
	const response = await request("/alpha/version.json");
	assert.equal(response.status, 302);
	assert.equal(
		response.headers.get("location"),
		"https://f003.backblazeb2.com/file/coinwatch/alpha/version.json"
	);
	assert.equal(response.headers.get("cache-control"), "no-store");
});

test("accepts the zone rewrite prefix", async () => {
	const response = await request("/file/coinwatch/alpha/version.json");
	assert.equal(response.status, 302);
	assert.equal(
		response.headers.get("location"),
		"https://f003.backblazeb2.com/file/coinwatch/alpha/version.json"
	);
});

test("keeps query strings and platform suffixes", async () => {
	const response = await request("/releases/v0.2.0/finter-linux?download=1");
	assert.equal(
		response.headers.get("location"),
		"https://f003.backblazeb2.com/file/coinwatch/releases/v0.2.0/finter-linux?download=1"
	);
});

test("rejects paths outside the release channels", async () => {
	for (const path of [
		"/",
		"/mail",
		"/alpha",
		"/alpha/../secret",
		"/alpha/%2e%2e/secret",
		"/file/coinwatch/alpha/../secret",
		"/file/coinwatch/other/file"
	]) {
		const response = await request(path);
		assert.equal(response.status, 404, path);
	}
});

test("rejects writes", async () => {
	const response = await request("/alpha/version.json", "PUT");
	assert.equal(response.status, 405);
	assert.equal(response.headers.get("allow"), "GET, HEAD");
});
