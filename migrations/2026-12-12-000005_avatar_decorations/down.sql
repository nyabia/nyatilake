DROP TABLE avatar_decoration_refresh;
UPDATE accounts SET extension_properties = extension_properties - 'avatar-decoration-selection'
WHERE extension_properties ? 'avatar-decoration-selection';
