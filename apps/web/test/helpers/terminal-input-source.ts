/** Share the shipped xterm key routing between the mobile and browser fixtures. */
import ts from 'typescript';
import { frontendDeclarations } from './frontend-declarations.js';

export function terminalInputSource(terminalSource: string) {
  const source = ts.createSourceFile(
    'terminal-ui.js',
    terminalSource,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.JS
  );
  const owners: ts.MethodDeclaration[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isMethodDeclaration(node) && ts.isIdentifier(node.name) && node.name.text === 'initTerminal')
      owners.push(node);
    ts.forEachChild(node, visit);
  };
  visit(source);
  if (owners.length !== 1 || !owners[0].body) throw new Error('Expected actual initTerminal lexical owner');
  const statements = owners[0].body.statements;
  const declarations = statements
    .filter(ts.isVariableStatement)
    .map((node) => node.getText(source))
    .join('\n');
  const closure = frontendDeclarations(declarations, [
    'createInputOwner',
    'inputOwner',
    'flushInput',
    'retainRawAction',
    'handleTerminalData',
  ]);
  const registrations = statements.filter((statement) => {
    if (!ts.isExpressionStatement(statement) || !ts.isCallExpression(statement.expression)) return false;
    const callee = statement.expression.expression;
    return (
      ts.isPropertyAccessExpression(callee) &&
      callee.name.text === 'onData' &&
      ts.isPropertyAccessExpression(callee.expression) &&
      callee.expression.name.text === 'terminal' &&
      callee.expression.expression.kind === ts.SyntaxKind.ThisKeyword
    );
  });
  if (registrations.length !== 1) throw new Error('Expected one actual terminal.onData registration');
  return { closure, registration: registrations[0].getText(source) };
}
