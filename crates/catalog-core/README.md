# Catalog client

Types and the blocking HTTP client shared by the Lab, the Installer and the [catalog API](../catalog-api/README.md). `CatalogClient` lists packs, downloads one and verifies its size and SHA-256, and publishes an archive. The publish token is only sent to `https://` addresses or to this computer. Call it from a worker thread.
