# The backup job: pg_dump of the same major version as the server, and age.
FROM postgres:18-alpine
RUN apk add --no-cache age && mkdir -p /backups && chown postgres:postgres /backups
COPY backup.sh restore.sh /usr/local/bin/
USER postgres
ENTRYPOINT []
CMD ["backup.sh", "run"]
