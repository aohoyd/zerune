module.exports.register = (ctx) => {
    const comments = ctx.GetService("Comments");
    ctx.AddMcpTool({
        name: "add_review_comment",
        description:
            "Add one local finding to the PR or MR review snapshot in the prompt. Use info for observations, warning for concrete issues, and critical for severe issues. Inline coordinates must fall in one diff hunk.",
        inputSchema: {
            type: "object",
            properties: {
                review: { type: "string", description: "Exact review snapshot reference supplied with this turn." },
                severity: { type: "string", enum: ["info", "warning", "critical"] },
                body: { type: "string", minLength: 1 },
                placement: {
                    type: "object",
                    properties: {
                        kind: { type: "string", enum: ["general", "inline"] },
                        path: {
                            type: "string",
                            description: "For inline findings, repository-relative path on the chosen side.",
                        },
                        side: { type: "string", enum: ["old", "new"] },
                        startLine: { type: "integer", minimum: 1 },
                        endLine: { type: "integer", minimum: 1, description: "Inclusive; defaults to startLine." },
                    },
                    required: ["kind"],
                    additionalProperties: false,
                },
            },
            required: ["review", "severity", "body", "placement"],
            additionalProperties: false,
        },
        call: async (args, context) => ({
            id: await comments.ReviewAddAsync(context.sessionId, args.review, args.body, args.placement, args.severity),
        }),
    });
};
