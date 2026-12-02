pub fn file_icon(content_type: String, filename: String) -> &'static str {
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    for (prefix, icon) in [
        ("image/", "file-image"),
        ("audio/", "file-audio"),
        ("video/", "file-video"),
    ] {
        if media.starts_with(prefix) {
            return icon;
        }
    }
    match media.as_str() {
        "application/pdf" => "file-pdf",
        "application/msword"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.oasis.opendocument.text" => "file-doc",
        "application/vnd.ms-excel"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.oasis.opendocument.spreadsheet" => "file-xls",
        "application/vnd.ms-powerpoint"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/vnd.oasis.opendocument.presentation" => "file-ppt",
        "application/zip"
        | "application/x-zip-compressed"
        | "application/x-7z-compressed"
        | "application/vnd.rar"
        | "application/x-rar-compressed"
        | "application/gzip"
        | "application/x-tar" => "file-zip",
        "text/csv" => "file-csv",
        "application/json"
        | "application/xml"
        | "text/xml"
        | "text/html"
        | "text/css"
        | "text/javascript"
        | "application/javascript" => "file-code",
        _ => match filename
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref()
            .unwrap_or("")
        {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "avif" | "bmp" | "ico" | "tif"
            | "tiff" | "heic" => "file-image",
            "mp4" | "webm" | "mov" | "mkv" | "avi" | "m4v" => "file-video",
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => "file-audio",
            "pdf" => "file-pdf",
            "doc" | "docx" | "odt" | "rtf" | "hwp" | "hwpx" => "file-doc",
            "xls" | "xlsx" | "ods" => "file-xls",
            "ppt" | "pptx" | "odp" => "file-ppt",
            "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" => "file-zip",
            "csv" | "tsv" => "file-csv",
            "cs" | "js" | "jsx" | "ts" | "tsx" | "py" | "rb" | "go" | "rs" | "java" | "c"
            | "cpp" | "h" | "php" | "html" | "css" | "json" | "xml" | "yaml" | "yml" | "sh"
            | "sql" | "toml" => "file-code",
            "txt" | "md" | "log" => "file-text",
            _ if media.starts_with("text/") => "file-text",
            _ => "file",
        },
    }
}
