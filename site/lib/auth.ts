import crypto from "node:crypto";

export function getConfiguredPublishToken(): string | null {
  const token = process.env.CATALOG_PUBLISH_TOKEN?.trim() ?? "";
  return token.length > 0 ? token : null;
}

export function isPublishEnabled(): boolean {
  return getConfiguredPublishToken() !== null;
}

function sha256Digest(value: string): Buffer {
  return crypto.createHash("sha256").update(value, "utf8").digest();
}

export function isAuthorizedToken(
  authorizationHeader: string | null | undefined,
  expectedToken: string | null | undefined = getConfiguredPublishToken(),
): boolean {
  if (!expectedToken || expectedToken.trim().length === 0) {
    return false;
  }
  if (!authorizationHeader || !authorizationHeader.startsWith("Bearer ")) {
    return false;
  }
  const given = authorizationHeader.slice("Bearer ".length).trim();
  if (given.length === 0) {
    return false;
  }
  const givenDigest = sha256Digest(given);
  const expectedDigest = sha256Digest(expectedToken.trim());
  return crypto.timingSafeEqual(givenDigest, expectedDigest);
}

export function isAuthorizedRequest(request: Request): boolean {
  return isAuthorizedToken(request.headers.get("authorization"));
}
