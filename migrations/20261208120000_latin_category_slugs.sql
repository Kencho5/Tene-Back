WITH transliterated AS (
    SELECT
        id,
        trim(BOTH '-' FROM regexp_replace(
            replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(
            replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(
            replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(
            replace(replace(replace(lower(slug),
                'ა', 'a'), 'ბ', 'b'), 'გ', 'g'), 'დ', 'd'), 'ე', 'e'), 'ვ', 'v'), 'ზ', 'z'),
                'თ', 't'), 'ი', 'i'), 'კ', 'k'), 'ლ', 'l'), 'მ', 'm'), 'ნ', 'n'), 'ო', 'o'),
                'პ', 'p'), 'ჟ', 'zh'), 'რ', 'r'), 'ს', 's'), 'ტ', 't'), 'უ', 'u'), 'ფ', 'p'),
                'ქ', 'k'), 'ღ', 'gh'), 'ყ', 'q'), 'შ', 'sh'), 'ჩ', 'ch'), 'ც', 'ts'), 'ძ', 'dz'),
                'წ', 'ts'), 'ჭ', 'ch'), 'ხ', 'kh'), 'ჯ', 'j'), 'ჰ', 'h'),
            '[^a-z0-9]+', '-', 'g'
        )) AS new_slug
    FROM categories
    WHERE slug !~ '^[a-z0-9]+(-[a-z0-9]+)*$'
)
UPDATE categories c
SET slug = t.new_slug
FROM transliterated t
WHERE c.id = t.id
  AND t.new_slug <> ''
  AND NOT EXISTS (SELECT 1 FROM categories o WHERE o.slug = t.new_slug)
  AND (SELECT count(*) FROM transliterated d WHERE d.new_slug = t.new_slug) = 1;
