use super::*;

fn can_export(extension: &str) -> bool {
    matches!(
        extension,
        "txt"
            | "md"
            | "markdown"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "pdf"
            | "rtf"
            | "doc"
            | "docx"
            | "odt"
            | "xls"
            | "xlsx"
            | "ods"
            | "ppt"
            | "pptx"
            | "odp"
            | "epub"
            | "mobi"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "tif"
            | "tiff"
            | "avif"
            | "heic"
            | "mp3"
            | "wav"
            | "flac"
            | "ogg"
            | "m4a"
            | "mp4"
            | "mkv"
            | "mov"
            | "avi"
            | "webm"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
    )
}

impl Session<'_> {
    pub(in crate::workspace::records::session) fn open_external(
        &self,
        input: &Value,
    ) -> Result<Value> {
        self.check(false)?;
        let (control, reader, directory, generation) = {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let control = self.file_version(&stores, string(input, "fileId"), None)?;
            require(control.revision() == number(input, "revision"), CONFLICT)?;
            require(!control.content_deleted, MISS)?;
            require(can_export(&control.extension), DENY)?;
            require(!self.has_conflict(&stores, &control.file)?, CONFLICT)?;
            let reader = stores.attachment_reader(
                &control.object,
                &control.relative_object(),
                control.size,
                control.content_hash.clone(),
                control.extension.clone(),
            )?;
            (
                control,
                reader,
                stores.path.join("files/.platform"),
                stores.g.generation.clone(),
            )
        };
        let mut name = string(input, "name").to_string();
        require(leaf(&name), ARG)?;
        if !name.contains('.') {
            name.push('.');
            name.push_str(&control.extension);
        }
        require(
            leaf(&name)
                && name
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(&control.extension)),
            DENY,
        )?;
        let copy = reader.read_only_copy(&directory, &name)?;
        let grants = {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let current = self.file_version(&stores, &control.file, None)?;
            require(
                stores.g.generation == generation
                    && current.version == control.version
                    && current.object == control.object
                    && current.revision() == control.revision()
                    && current.content_hash == control.content_hash
                    && !current.content_deleted
                    && !self.has_conflict(&stores, &control.file)?,
                CONFLICT,
            )?;
            stores.attachments.clone()
        };
        self.check(false)?;
        self.check(true)?;
        grants.dispatch(&generation, copy, |path| {
            self.authority
                .open(path, &control.content_hash, control.size)
        })?;
        self.check(true).map_err(|_| UNKNOWN)?;
        Ok(Value::Null)
    }
}
