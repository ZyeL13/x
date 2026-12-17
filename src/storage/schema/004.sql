CREATE TABLE provider_token_usage(
 day_wib TEXT NOT NULL, provider TEXT NOT NULL,
 tokens INTEGER NOT NULL DEFAULT 0 CHECK(tokens>=0),
 PRIMARY KEY(day_wib,provider)
);
UPDATE service_state SET schema_version=4;
