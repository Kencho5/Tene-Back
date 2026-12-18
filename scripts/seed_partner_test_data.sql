DO $$
DECLARE
    partner_email CONSTANT TEXT := 'gstation555@gmail.com';
    pid INTEGER;
    discount NUMERIC;
    statuses TEXT[] := ARRAY[
        'approved', 'prepared', 'shipped', 'shipped_same_day',
        'delivered', 'delivered', 'finance_cleared', 'delivered',
        'declined', 'refunded'
    ];
    first_names TEXT[] := ARRAY['ნინო', 'გიორგი', 'ანა', 'ლუკა', 'მარიამ', 'დავით', 'სალომე', 'ნიკა', 'თამარ', 'ლევან'];
    last_names TEXT[] := ARRAY['ბერიძე', 'კაპანაძე', 'მაისურაძე', 'გელაშვილი', 'ლომიძე', 'ჯავახიშვილი', 'ხარაზიშვილი', 'ცერცვაძე', 'ქავთარაძე', 'ნოზაძე'];
    cities TEXT[] := ARRAY['tbilisi', 'tbilisi', 'batumi', 'kutaisi', 'tbilisi', 'rustavi', 'tbilisi', 'gori', 'tbilisi', 'batumi'];
    regions TEXT[] := ARRAY['vake-saburtalo', 'isani-samgori', NULL, NULL, 'didube-chughureti', NULL, 'gldani-nadzaladevi', NULL, 'dzveli-tbilisi', NULL];
    i INTEGER;
    order_db_id INTEGER;
    subtotal NUMERIC;
    commission NUMERIC;
    delivery NUMERIC;
    cod_fee NUMERIC;
    item RECORD;
    qty INTEGER;
    retail NUMERIC;
    dealer NUMERIC;
    sale NUMERIC;
    earned BIGINT;
BEGIN
    SELECT id INTO pid FROM users WHERE email = partner_email;
    IF pid IS NULL THEN
        RAISE EXCEPTION 'user % not found', partner_email;
    END IF;

    UPDATE users SET role = 'partner', updated_at = NOW() WHERE id = pid;

    INSERT INTO partners (user_id, company_name, website, phone_number, discount_percent, note)
    VALUES (pid, 'ტესტ პარტნიორი', 'https://example.com', '555000000', 10, 'ტესტური მონაცემები')
    ON CONFLICT (user_id) DO NOTHING;

    SELECT discount_percent INTO discount FROM partners WHERE user_id = pid;

    DELETE FROM partner_payouts WHERE partner_id = pid AND note LIKE '[TEST]%';
    DELETE FROM orders WHERE partner_id = pid AND order_id LIKE 'TST%';

    FOR i IN 1..array_length(statuses, 1) LOOP
        delivery := 6;

        INSERT INTO orders (
            user_id, order_id, amount, status, customer_type, customer_name, customer_surname,
            email, phone_number, address, city, region, details, delivery_type, delivery_time,
            delivery_price, payment_method, source, created_by_user_id, partner_id,
            partner_commission, external_order_id, created_at, updated_at
        )
        VALUES (
            pid, 'TST' || lpad(i::TEXT, 5, '0'), 0, statuses[i], 'individual', first_names[i], last_names[i],
            partner_email, '99559' || lpad((1000000 + i * 7919)::TEXT, 7, '0'),
            'ტესტის ქ. ' || i, cities[i], regions[i], 'სართული ' || (i % 5 + 1),
            'delivery', 'next_day', (delivery * 100)::INTEGER, 'cash_on_delivery', 'web', pid, pid,
            0, CASE WHEN i % 3 = 0 THEN 'SHOP-' || (1000 + i) END,
            NOW() - ((array_length(statuses, 1) - i) * INTERVAL '2 days') - (i * INTERVAL '37 minutes'),
            NOW()
        )
        RETURNING id INTO order_db_id;

        subtotal := 0;
        commission := 0;

        FOR item IN
            SELECT p.id, p.name, p.price, p.discounted_price, img.color,
                   jsonb_build_object(
                       'product_id', img.product_id, 'image_uuid', img.image_uuid,
                       'extension', img.extension, 'color', img.color,
                       'is_primary', img.is_primary, 'quantity', img.quantity
                   ) AS image
            FROM products p
            JOIN LATERAL (
                SELECT * FROM product_images pi
                WHERE pi.product_id = p.id AND pi.quantity > 0
                ORDER BY pi.is_primary DESC, pi.id
                LIMIT 1
            ) img ON TRUE
            WHERE p.enabled AND p.cable_type_id IS NULL
            ORDER BY md5(p.id || i::TEXT)
            LIMIT 1 + (i % 3)
        LOOP
            qty := 1 + (i % 2);
            retail := CASE
                WHEN item.discounted_price IS NOT NULL AND item.discounted_price < item.price THEN item.discounted_price
                ELSE item.price
            END;
            dealer := round(retail * (100 - discount) / 100, 2);
            sale := CASE WHEN i % 4 = 0 THEN round(retail * 1.05, 2) ELSE retail END;

            INSERT INTO order_items (order_id, product_id, color, quantity, price_at_purchase, product_name, product_image, partner_price)
            VALUES (order_db_id, item.id, item.color, qty, sale, item.name, item.image, dealer);

            subtotal := subtotal + sale * qty;
            commission := commission + (sale - dealer) * qty;
        END LOOP;

        cod_fee := CASE WHEN subtotal <= 40 THEN 2 ELSE round(subtotal * 0.05, 2) END;

        UPDATE orders
        SET amount = round((subtotal + delivery + cod_fee) * 100)::INTEGER,
            partner_commission = round(commission * 100)::INTEGER
        WHERE id = order_db_id;
    END LOOP;

    SELECT COALESCE(SUM(partner_commission), 0) INTO earned
    FROM orders
    WHERE partner_id = pid AND status IN ('delivered', 'finance_cleared');

    IF earned > 100 THEN
        INSERT INTO partner_payouts (partner_id, amount, note, created_by_user_id, created_at)
        VALUES (pid, (earned / 2)::INTEGER, '[TEST] საბანკო გადარიცხვა', pid, NOW() - INTERVAL '3 days');
    END IF;

    RAISE NOTICE 'seeded partner % (user id %)', partner_email, pid;
END $$;
