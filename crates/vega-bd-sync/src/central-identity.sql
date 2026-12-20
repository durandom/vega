SELECT DATABASE() AS db,
       (SELECT value FROM metadata WHERE `key` = '_project_id') AS project_id,
       (SELECT value FROM config WHERE `key` = 'issue_prefix') AS prefix
