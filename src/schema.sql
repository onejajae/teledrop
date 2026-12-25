CREATE TABLE IF NOT EXISTS Drops (
    Id TEXT NOT NULL PRIMARY KEY,
    Slug TEXT NOT NULL,
    Description TEXT,
    IsPrivate INTEGER NOT NULL,
    DropPasswordHash TEXT,
    IsFavorite INTEGER NOT NULL,
    FileName TEXT NOT NULL,
    FileHash TEXT NOT NULL,
    FileSizeBytes INTEGER NOT NULL,
    ContentType TEXT NOT NULL,
    Location TEXT NOT NULL,
    CreatedAt TEXT NOT NULL,
    UpdatedAt TEXT,
    CONSTRAINT CK_Drops_PrivateHasNoPassword CHECK (IsPrivate = 0 OR DropPasswordHash IS NULL)
);
CREATE UNIQUE INDEX IF NOT EXISTS IX_Drops_Slug ON Drops(Slug);
UPDATE Drops SET Id = upper(Id) WHERE Id <> upper(Id);
CREATE TABLE IF NOT EXISTS TeledropKeys (Id INTEGER PRIMARY KEY CHECK (Id=1), Secret BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS OwnerSessions (
    Id TEXT PRIMARY KEY NOT NULL,
    Browser TEXT UNIQUE NOT NULL,
    PurgeAfter INTEGER NOT NULL
);
-- At startup no uploads are in progress. A running upload can outlive its cookie.
DELETE FROM OwnerSessions WHERE PurgeAfter <= unixepoch();
