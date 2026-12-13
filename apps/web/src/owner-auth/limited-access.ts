export function limitedAsset(method: string, path: string): boolean {
  return (
    method === 'GET' &&
    (['/office', '/office.js', '/office.css', '/owner/account', '/owner/owner.js', '/owner/login'].includes(path) ||
      /^\/assets\/avatars\/(?:pack-manifest\.json|pack-(?:0[1-9]|[1-9][0-9]|1[0-4][0-9]|15[01])\.png)$/.test(path))
  );
}
