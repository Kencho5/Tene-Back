CREATE FUNCTION product_stock(target_id TEXT)
RETURNS INTEGER AS $$
    SELECT COALESCE(SUM(color_stock), 0)::INTEGER
    FROM (
        SELECT MAX(quantity) AS color_stock
        FROM product_images
        WHERE product_id = target_id
        GROUP BY color
    ) colors;
$$ LANGUAGE sql STABLE;

CREATE OR REPLACE FUNCTION sync_product_quantity()
RETURNS TRIGGER AS $$
BEGIN
    UPDATE products
    SET quantity = product_stock(COALESCE(NEW.product_id, OLD.product_id))
    WHERE id = COALESCE(NEW.product_id, OLD.product_id);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER trg_sync_product_quantity ON product_images;

CREATE TRIGGER trg_sync_product_quantity
AFTER INSERT OR UPDATE OF quantity, color OR DELETE ON product_images
FOR EACH ROW EXECUTE FUNCTION sync_product_quantity();

UPDATE products p
SET quantity = stock.quantity
FROM (
    SELECT product_id, product_stock(product_id) AS quantity
    FROM product_images
    GROUP BY product_id
    HAVING COUNT(*) > 1
) stock
WHERE p.id = stock.product_id AND p.quantity <> stock.quantity;
